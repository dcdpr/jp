use std::{collections::BTreeSet, error::Error};

use camino::Utf8Path;
use jp_attachment::{
    BoxedHandler, ENV_PARAM, HANDLERS, Handler, HandlerFuture, Resource, child_env,
    distributed_slice, env_names, linkme, percent_decode_str, percent_encode_str, typetag,
};
use serde::{Deserialize, Serialize};
use url::Url;

#[distributed_slice(HANDLERS)]
#[linkme(crate = linkme)]
static HANDLER: fn() -> BoxedHandler = handler;

fn handler() -> BoxedHandler {
    (Box::new(Commands::default()) as Box<dyn Handler>).into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Commands(BTreeSet<Command>);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Command {
    cmd: String,
    args: Vec<String>,
    description: Option<String>,

    /// Additional environment variables forwarded to the command beyond
    /// [`jp_attachment::BASE_ENV_VARS`].
    #[serde(default)]
    env: Vec<String>,
}

impl Command {
    fn to_uri(&self, scheme: &str) -> Result<Url, Box<dyn std::error::Error + Send + Sync>> {
        let mut query_pairs = self
            .args
            .iter()
            .map(|v| format!("arg={}", percent_encode_str(v)))
            .collect::<Vec<_>>();

        query_pairs.extend(
            self.env
                .iter()
                .map(|name| format!("{ENV_PARAM}={}", percent_encode_str(name))),
        );

        if let Some(prefix) = &self.description {
            query_pairs.push(format!("description={}", percent_encode_str(prefix)));
        }

        let mut uri = format!("{scheme}://{}", self.cmd);
        if !query_pairs.is_empty() {
            uri.push_str(&format!("?{}", query_pairs.join("&")));
        }

        Ok(Url::parse(&uri)?)
    }
}

/// Output from a command.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Output {
    /// The standard output of the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    stdout: Option<String>,

    /// The standard error of the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    stderr: Option<String>,

    /// The exit code of the command.
    code: i32,
}

impl Output {
    pub fn try_to_xml(&self) -> Result<String, Box<dyn Error + Send + Sync>> {
        let mut buffer = String::new();
        let mut serializer = quick_xml::se::Serializer::new(&mut buffer);
        serializer.indent(' ', 2);
        self.serialize(serializer)?;
        Ok(buffer)
    }
}

#[typetag::serde(name = "cmd")]
impl Handler for Commands {
    fn scheme(&self) -> &'static str {
        "cmd"
    }

    fn canonical(&self, uri: &Url) -> Result<Url, Box<dyn Error + Send + Sync>> {
        uri_to_command(uri)?.to_uri(self.scheme())
    }

    fn add<'a>(&'a mut self, uri: &'a Url, _cwd: &'a Utf8Path) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.insert(uri_to_command(uri)?);

            Ok(())
        })
    }

    fn remove<'a>(&'a mut self, uri: &'a Url) -> HandlerFuture<'a, ()> {
        Box::pin(async move {
            self.0.remove(&uri_to_command(uri)?);

            Ok(())
        })
    }

    fn list(&self) -> HandlerFuture<'_, Vec<Url>> {
        Box::pin(async move {
            let mut commands = vec![];
            for command in &self.0 {
                commands.push(command.to_uri(self.scheme())?);
            }

            Ok(commands)
        })
    }

    fn get<'a>(&'a self, root: &'a Utf8Path) -> HandlerFuture<'a, Vec<Resource>> {
        Box::pin(async move {
            let mut resources = vec![];
            for command in &self.0 {
                let cmd_line = std::iter::once(command.cmd.clone())
                    .chain(command.args.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" ");

                // A failed spawn yields a bare `io::Error` ("No such file or
                // directory") that doesn't name the binary, so attach the command
                // line here while we still have it.
                let output = duct::cmd(command.cmd.as_str(), command.args.as_slice())
                    .dir(root)
                    .full_env(child_env(&command.env))
                    .stdout_capture()
                    .stderr_capture()
                    .unchecked()
                    .run()
                    .map_err(|e| format!("failed to run command `{cmd_line}`: {e}"))?;

                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);

                let output = Output {
                    stdout: (!stdout.is_empty()).then(|| stdout.to_string()),
                    stderr: (!stderr.is_empty()).then(|| stderr.to_string()),
                    code: output.status.code().unwrap_or(0),
                };

                let uri = command.to_uri(self.scheme())?;
                let mut resource = Resource::text(uri, output.try_to_xml()?).with_name(cmd_line);
                resource.description = command.description.clone();
                resources.push(resource);
            }

            Ok(resources)
        })
    }
}

fn uri_to_command(uri: &Url) -> Result<Command, Box<dyn Error + Send + Sync>> {
    if uri.cannot_be_a_base() {
        return parse_opaque_command(uri);
    }

    let cmd = uri.host_str().ok_or("Invalid command URI")?;
    let args = uri
        .query_pairs()
        .filter_map(|(k, v)| {
            (k == "arg" || k == "args" || k == "arg[]" || k == "args[]").then(|| v.to_string())
        })
        .map(|v| percent_decode_str(&v))
        .collect::<Result<Vec<_>, _>>()?;

    let description = uri
        .query_pairs()
        .find_map(|(k, v)| (k == "description").then(|| v.to_string()));

    Ok(Command {
        cmd: cmd.to_string(),
        args,
        description,
        env: env_names(uri)?,
    })
}

/// Parse an opaque-path URL like `cmd:git diff --cached`.
///
/// The path is split using shell-word rules, so quoting works: `cmd:git commit
/// -m 'hello world'` produces `["git", "commit", "-m", "hello world"]`
fn parse_opaque_command(uri: &Url) -> Result<Command, Box<dyn Error + Send + Sync>> {
    let parts = shlex::split(uri.path()).ok_or("Invalid shell quoting in command")?;
    let (cmd, args) = parts.split_first().ok_or("Empty command")?;

    let description = uri
        .query_pairs()
        .find_map(|(k, v)| (k == "description").then(|| v.to_string()));

    Ok(Command {
        cmd: cmd.clone(),
        args: args.to_vec(),
        description,
        env: env_names(uri)?,
    })
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
