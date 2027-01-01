//! The plugin's settings, read from `plugins.command.review.options`.
//!
//! ```toml
//! [plugins.command.review.options]
//! dir = ".jp/reviews"
//! cfg = ["skill/review"]
//! base = ["git", "show", "HEAD:./{path}"]
//! assistant = "jp"
//! max_chars = 600
//! bind = "127.0.0.1"
//! port = 3001
//! allowed_hosts = ["my-machine.local"]
//!
//! [plugins.command.review.options.delegate]
//! default = "rfd"
//! max_chars = 2000
//!
//! [plugins.command.review.options.delegate.profiles.rfd]
//! label = "RFD review"
//! cfg = ["review/delegate", "personas/rfd-reviewer"]
//! ```
//!
//! A review of a comparison follows the files one of the `comparisons` finds
//! changed ([`Comparison`]), which `jp review init DIR --vcs git` writes:
//!
//! ```toml
//! [plugins.command.review.options]
//! compare = "branch"
//! generated = ["**/Cargo.lock", "**/*.snap"]
//!
//! [plugins.command.review.options.comparisons.branch]
//! label = "Changes on this branch"
//! diff = ["git", "diff", "--merge-base", "{base}", "--unified=1000000"]
//! new_files = ["git", "ls-files", "--others", "--exclude-standard"]
//! log = ["git", "log", "--format=%B", "{base}..HEAD"]
//! args = { base = "main" }
//! ```
//!
//! Every option is optional.
//! Keys this plugin doesn't read are ignored, so a configuration written for a
//! newer `jp-review` still loads.
//! A flag on the command line wins over its option ([`Overrides`]).

use std::{collections::BTreeMap, net::SocketAddr};

use camino::{Utf8Path, Utf8PathBuf};
use glob::{MatchOptions, Pattern};
use jp_plugin::server::Listen;
use serde::Deserialize;
use serde_json::{Map, Value};

/// Where reviews are stored, inside the workspace's user-local storage
/// directory, when `dir` isn't set.
const DEFAULT_DIR: &str = "review";

/// The author written on the assistant's replies and comments when `assistant`
/// isn't set.
const DEFAULT_ASSISTANT: &str = "assistant";

/// Default maximum character count for assistant replies and comments.
const DEFAULT_MAX_CHARS: usize = 600;

/// Default maximum character count for a proposal's body: a finding with its
/// reasoning runs longer than a reply.
const DEFAULT_PROPOSAL_CHARS: usize = 2000;

/// Default port for `jp review serve`.
const DEFAULT_PORT: u16 = 3001;

/// Config path of the options a pass forwards to its turn.
const OPTIONS_KEY: &str = "plugins.command.review.options";

/// Resolved plugin options from `plugins.command.review.options` and CLI
/// overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Options {
    /// Directory where reviews are stored; relative paths resolve against the
    /// workspace root.
    pub dir: Option<Utf8PathBuf>,

    /// `--cfg` arguments applied to every pass turn.
    pub cfg: Vec<String>,

    /// Command run to capture the base version of each file when starting a
    /// review (`{path}` is replaced with the file path).
    pub base: Option<Vec<String>>,

    /// Author name recorded on assistant replies and comments.
    pub assistant: String,

    /// Maximum character count for assistant replies and comments.
    pub max_chars: usize,

    /// Listener settings (`bind`, `port`, and `allowed_hosts`) for `jp review
    /// serve`.
    pub listen: Listen,

    /// The `delegate` section: the profiles delegated reviews run under.
    pub delegate: Delegate,

    /// The comparison a review follows when none is named.
    pub compare: Option<String>,

    /// Glob patterns, matched against paths relative to the workspace root, of
    /// the files each version marks as generated.
    pub generated: Vec<String>,

    /// The comparisons a review can follow, by name.
    pub comparisons: BTreeMap<String, Comparison>,
}

/// A comparison between an earlier workspace state and the working tree, as
/// commands that print it.
///
/// Each command is a program and its arguments, run in the workspace root
/// without a shell.
/// A `{name}` in an argument is replaced with the value of the argument `name`,
/// which `args` gives a default for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Comparison {
    /// What a person reads; the comparison's name when unset.
    pub label: Option<String>,

    /// Prints the differing files as a diff in git's format, with every line of
    /// each file as context.
    pub diff: Vec<String>,

    /// Prints the paths of files the diff leaves out, one per line, such as
    /// files the version control system doesn't track yet.
    pub new_files: Option<Vec<String>>,

    /// Prints the descriptions of the changes compared, such as commit
    /// messages.
    pub log: Option<Vec<String>>,

    /// The default value of each `{name}` placeholder.
    pub args: BTreeMap<String, String>,
}

/// The profiles a delegated review runs under, from `delegate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delegate {
    /// The profile run when none is named.
    pub default: Option<String>,

    /// Maximum character count for a proposal's body.
    pub max_chars: usize,

    pub profiles: BTreeMap<String, Profile>,
}

/// A profile a delegated review runs under.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    /// What a person reads; the profile's name when unset.
    pub label: Option<String>,

    /// `--cfg` arguments the delegated review runs under, after the options
    /// forwarded to every turn.
    pub cfg: Vec<String>,
}

/// What the command line sets in place of an option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Overrides {
    /// `--dir`: where reviews are stored, relative to the workspace root.
    pub dir: Option<Utf8PathBuf>,

    /// `jp review serve`'s `--bind`, `--port`, and `--allowed-host`.
    pub listen: Listen,

    /// `jp review serve`'s `--ui-dir`, made absolute: the directory to serve
    /// the browser UI from in place of the one built in.
    pub ui: Option<Utf8PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dir: None,
            cfg: vec![],
            base: None,
            assistant: DEFAULT_ASSISTANT.to_owned(),
            max_chars: DEFAULT_MAX_CHARS,
            listen: Listen::default(),
            delegate: Delegate::default(),
            compare: None,
            generated: vec![],
            comparisons: BTreeMap::new(),
        }
    }
}

impl Default for Delegate {
    fn default() -> Self {
        Self {
            default: None,
            max_chars: DEFAULT_PROPOSAL_CHARS,
            profiles: BTreeMap::new(),
        }
    }
}

/// The options as the configuration writes them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    dir: Option<Utf8PathBuf>,
    cfg: Vec<String>,
    base: Option<Vec<String>>,
    assistant: Option<String>,
    max_chars: Option<usize>,
    delegate: RawDelegate,
    compare: Option<String>,
    generated: Vec<String>,
    comparisons: BTreeMap<String, Comparison>,
}

/// The `delegate` section as the configuration writes it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawDelegate {
    default: Option<String>,
    max_chars: Option<usize>,
    profiles: BTreeMap<String, Profile>,
}

impl Options {
    /// Read the options the host passed in `init`.
    ///
    /// The error names the setting and says what is wrong with it, for the user
    /// to fix in their configuration.
    pub(crate) fn read(options: &Map<String, Value>) -> Result<Self, String> {
        let raw: Raw = serde_json::from_value(Value::Object(options.clone()))
            .map_err(|error| format!("`plugins.command.review.options` is invalid: {error}."))?;

        if raw
            .dir
            .as_ref()
            .is_some_and(|dir| dir.as_str().trim().is_empty())
        {
            return Err("`plugins.command.review.options.dir` is empty.".to_owned());
        }

        let no_program =
            |base: &Vec<String>| base.first().is_none_or(|first| first.trim().is_empty());
        if raw.base.as_ref().is_some_and(no_program) {
            return Err(
                "`plugins.command.review.options.base` needs a program to run, as in `[\"git\", \
                 \"show\", \"HEAD:./{path}\"]`."
                    .to_owned(),
            );
        }

        Ok(Self {
            dir: raw.dir,
            cfg: raw.cfg,
            base: raw.base,
            assistant: assistant(raw.assistant)?,
            max_chars: max_chars(raw.max_chars, "max_chars", DEFAULT_MAX_CHARS)?,
            listen: Listen::from_options(options, "review")?,
            delegate: delegate(raw.delegate)?,
            compare: compare(raw.compare, &raw.comparisons)?,
            generated: generated(raw.generated)?,
            comparisons: comparisons(raw.comparisons)?,
        })
    }

    /// These options, with what `overrides` sets in their place.
    pub(crate) fn with(mut self, overrides: &Overrides) -> Self {
        if let Some(dir) = &overrides.dir {
            self.dir = Some(dir.clone());
        }

        self
    }

    /// The configurations a pass runs its turn under, before any the pass
    /// itself names.
    ///
    /// First `assistant`, `max_chars`, and `dir` when it is set, as these
    /// options hold them, then `cfg`, so a value `cfg` sets wins.
    /// The tools that answer a pass read their options from the turn, and a
    /// conversation's configuration doesn't follow later edits to the config
    /// files, so without these a turn could store its replies in another
    /// directory, or hold them to an older limit.
    /// Each is a JSON assignment (`KEY:=VALUE`), which keeps `max_chars` a
    /// number where `KEY=VALUE` would make it a string.
    pub(crate) fn pass_cfg(&self) -> Vec<String> {
        self.forwarded()
            .into_iter()
            .chain(self.cfg.iter().cloned())
            .collect()
    }

    /// The configurations a delegated review runs its turn under: the options a
    /// pass forwards, and `delegate.max_chars`, then the profile's `cfg`.
    ///
    /// Sent on every run, so an edited profile reaches the profile's
    /// conversation on its next run, and an unchanged one records nothing.
    pub(crate) fn delegate_cfg(&self, profile: &Profile) -> Vec<String> {
        let max_chars = format!(
            "{OPTIONS_KEY}.delegate.max_chars:={}",
            self.delegate.max_chars
        );

        self.forwarded()
            .into_iter()
            .chain([max_chars])
            .chain(profile.cfg.iter().cloned())
            .collect()
    }

    /// `assistant`, `max_chars`, and `dir` when it is set, as JSON assignments.
    fn forwarded(&self) -> Vec<String> {
        let mut forwarded = vec![
            ("assistant", Value::from(self.assistant.as_str())),
            ("max_chars", Value::from(self.max_chars)),
        ];
        if let Some(dir) = &self.dir {
            forwarded.push(("dir", Value::from(dir.as_str())));
        }

        forwarded
            .into_iter()
            .map(|(key, value)| format!("{OPTIONS_KEY}.{key}:={value}"))
            .collect()
    }

    /// The profile `named` names, or the default one when unnamed: the
    /// `default` option, or the only profile.
    ///
    /// The error says which profiles there are, or how to add one.
    pub(crate) fn profile(&self, named: Option<&str>) -> Result<(String, &Profile), String> {
        let profiles = &self.delegate.profiles;
        if profiles.is_empty() {
            return Err("No delegated review profile is configured; add one under \
                        `plugins.command.review.options.delegate.profiles`, as in \
                        `[...profiles.rfd] cfg = [\"personas/rfd-reviewer\"]`."
                .to_owned());
        }

        let name = match (named, &self.delegate.default) {
            (Some(named), _) => named.to_owned(),
            (None, Some(default)) => default.clone(),
            (None, None) if profiles.len() == 1 => {
                profiles.keys().next().cloned().unwrap_or_default()
            }
            (None, None) => {
                return Err(format!(
                    "Name a profile with `--profile`: {}. Or set \
                     `plugins.command.review.options.delegate.default`.",
                    self.profile_names()
                ));
            }
        };

        profiles
            .get(&name)
            .map(|profile| (name.clone(), profile))
            .ok_or_else(|| {
                format!(
                    "No delegated review profile `{name}`; the profiles are {}.",
                    self.profile_names()
                )
            })
    }

    /// Every profile's name, quoted and joined: `` `rfd`, `security` ``.
    fn profile_names(&self) -> String {
        self.delegate
            .profiles
            .keys()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The comparison `named` names, or the default one when unnamed: the
    /// `compare` option, or the only comparison.
    ///
    /// The error says which comparisons there are, or how to add one.
    pub(crate) fn comparison(&self, named: Option<&str>) -> Result<(String, &Comparison), String> {
        let comparisons = &self.comparisons;
        if comparisons.is_empty() {
            return Err(format!(
                "No comparison is configured; `jp review init DIR --vcs git` writes the ones for \
                 git, under `{OPTIONS_KEY}.comparisons`."
            ));
        }

        let name = match (named, &self.compare) {
            (Some(named), _) => named.to_owned(),
            (None, Some(default)) => default.clone(),
            (None, None) if comparisons.len() == 1 => {
                comparisons.keys().next().cloned().unwrap_or_default()
            }
            (None, None) => {
                return Err(format!(
                    "Name a comparison: {}. Or set `{OPTIONS_KEY}.compare`.",
                    self.comparison_names()
                ));
            }
        };

        comparisons
            .get(&name)
            .map(|comparison| (name.clone(), comparison))
            .ok_or_else(|| {
                format!(
                    "No comparison `{name}`; the comparisons are {}.",
                    self.comparison_names()
                )
            })
    }

    /// Every comparison's name, quoted and joined: `` `branch`, `uncommitted`
    /// ``.
    fn comparison_names(&self) -> String {
        self.comparisons
            .keys()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The `generated` patterns, to match paths against.
    pub(crate) fn generated(&self) -> Generated {
        // `read` refused a pattern that doesn't parse.
        Generated(
            self.generated
                .iter()
                .filter_map(|pattern| Pattern::new(pattern).ok())
                .collect(),
        )
    }

    /// The profiles, as the HTTP API lists them.
    pub(crate) fn profiles(&self) -> Vec<jp_review_api::Profile> {
        let default = self.profile(None).ok().map(|(name, _)| name);

        self.delegate
            .profiles
            .keys()
            .map(|name| jp_review_api::Profile {
                name: name.clone(),
                label: self.label(name),
                default: default.as_deref() == Some(name.as_str()),
            })
            .collect()
    }

    /// What a person reads for the profile `name`: its label, or its name when
    /// it has none or isn't configured.
    pub(crate) fn label(&self, name: &str) -> String {
        self.delegate
            .profiles
            .get(name)
            .and_then(|profile| profile.label.clone())
            .unwrap_or_else(|| name.to_owned())
    }

    /// The address to listen on: the flags where they are set, then the `bind`
    /// and `port` options, then `127.0.0.1` on port 3001.
    pub(crate) fn listen_on(&self, flags: &Listen) -> SocketAddr {
        self.listen.address(flags, DEFAULT_PORT)
    }

    /// The directory reviews are stored in.
    ///
    /// `dir` against the workspace `root`, or `review` in the workspace's
    /// user-local storage directory, `user_workspace`, when `dir` is unset.
    pub(crate) fn store_dir(
        &self,
        root: &Utf8Path,
        user_workspace: Option<&Utf8Path>,
    ) -> Result<Utf8PathBuf, String> {
        match (&self.dir, user_workspace) {
            (Some(dir), _) => Ok(root.join(dir)),
            (None, Some(storage)) => Ok(storage.join(DEFAULT_DIR)),
            (None, None) => Err(
                "This workspace has no user-local storage to keep reviews in; set \
                 `plugins.command.review.options.dir` to a directory for them."
                    .to_owned(),
            ),
        }
    }
}

/// The files the `generated` option marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Generated(Vec<Pattern>);

impl Generated {
    /// Whether `path`, relative to the workspace root, matches a pattern.
    ///
    /// A `*` matches within one directory, and `**/` any number of them.
    pub(crate) fn matches(&self, path: &str) -> bool {
        let options = MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };

        self.0
            .iter()
            .any(|pattern| pattern.matches_with(path, options))
    }
}

impl Comparison {
    /// The value of every argument of the comparison: `given`, and the default
    /// of each argument it leaves out.
    ///
    /// Refused when `given` names an argument the comparison has no default
    /// for, or a value that is empty or starts with `-`, which the program run
    /// would read as an option.
    pub(crate) fn arguments(
        &self,
        given: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut arguments = self.args.clone();
        for (name, value) in given {
            if !self.args.contains_key(name) {
                let known: Vec<String> = self.args.keys().map(|key| format!("`{key}`")).collect();
                return Err(if known.is_empty() {
                    format!("The comparison takes no arguments, and `{name}` is given.")
                } else {
                    format!(
                        "The comparison takes no argument `{name}`; its arguments are {}.",
                        known.join(", ")
                    )
                });
            }
            argument_value(name, value)?;
            arguments.insert(name.clone(), value.clone());
        }

        Ok(arguments)
    }
}

/// Refuse a value for the argument `name` that is empty or starts with `-`.
fn argument_value(name: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("The argument `{name}` is empty."));
    }
    if value.starts_with('-') {
        return Err(format!(
            "The argument `{name}` starts with `-`, which the command would read as an option: \
             `{value}`."
        ));
    }

    Ok(())
}

/// The `compare` option, naming a configured comparison.
fn compare(
    raw: Option<String>,
    comparisons: &BTreeMap<String, Comparison>,
) -> Result<Option<String>, String> {
    if let Some(name) = &raw
        && !comparisons.contains_key(name)
    {
        return Err(format!(
            "`{OPTIONS_KEY}.compare` names unknown comparison `{name}`; configure it under \
             `{OPTIONS_KEY}.comparisons`."
        ));
    }

    Ok(raw)
}

/// The `generated` option: glob patterns that parse.
fn generated(raw: Vec<String>) -> Result<Vec<String>, String> {
    for pattern in &raw {
        Pattern::new(pattern).map_err(|error| {
            format!(
                "`{OPTIONS_KEY}.generated` holds `{pattern}`, which is no glob pattern: {error}."
            )
        })?;
    }

    Ok(raw)
}

/// The `comparisons` option: each with a `diff` command, commands that name a
/// program, and default arguments a command can take.
fn comparisons(raw: BTreeMap<String, Comparison>) -> Result<BTreeMap<String, Comparison>, String> {
    for (name, comparison) in &raw {
        let key = format!("{OPTIONS_KEY}.comparisons.{name}");
        let commands = [
            ("diff", Some(&comparison.diff)),
            ("new_files", comparison.new_files.as_ref()),
            ("log", comparison.log.as_ref()),
        ];
        for (option, command) in commands {
            let Some(command) = command else { continue };
            if command
                .first()
                .is_none_or(|program| program.trim().is_empty())
            {
                return Err(format!(
                    "`{key}.{option}` needs a program to run, as in `[\"git\", \"diff\"]`."
                ));
            }
        }
        for (argument, value) in &comparison.args {
            argument_value(argument, value).map_err(|error| format!("`{key}.args`: {error}"))?;
        }
    }

    Ok(raw)
}

/// The `assistant` option: a name on one line, or the default.
fn assistant(raw: Option<String>) -> Result<String, String> {
    let Some(name) = raw else {
        return Ok(DEFAULT_ASSISTANT.to_owned());
    };

    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(
            "`plugins.command.review.options.assistant` must be a name on one line.".to_owned(),
        );
    }

    Ok(name.to_owned())
}

/// A `max_chars` option, at `key` under the options: at least one character, or
/// `default`.
fn max_chars(raw: Option<usize>, key: &str, default: usize) -> Result<usize, String> {
    match raw {
        None => Ok(default),
        Some(0) => Err(format!(
            "`{OPTIONS_KEY}.{key}` must allow at least one character."
        )),
        Some(max) => Ok(max),
    }
}

/// The `delegate` section, with a `default` naming a configured profile.
fn delegate(raw: RawDelegate) -> Result<Delegate, String> {
    if let Some(default) = &raw.default
        && !raw.profiles.contains_key(default)
    {
        return Err(format!(
            "`{OPTIONS_KEY}.delegate.default` names unknown profile `{default}`; configure it \
             under `{OPTIONS_KEY}.delegate.profiles`."
        ));
    }

    Ok(Delegate {
        default: raw.default,
        max_chars: max_chars(raw.max_chars, "delegate.max_chars", DEFAULT_PROPOSAL_CHARS)?,
        profiles: raw.profiles,
    })
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
