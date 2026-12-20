use camino::Utf8Path;
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde_json::{Map, Value};

use crate::util::{OneOrMany, ToolResult};

pub(crate) async fn git_add_intent(
    root: &Utf8Path,
    paths: OneOrMany<String>,
    options: &Map<String, Value>,
) -> ToolResult {
    let env = super::env_from_options(options);
    git_add_intent_impl(root, &paths, &SystemProcessRunner, &env)
}

fn git_add_intent_impl<R: ProcessRunner>(
    root: &Utf8Path,
    paths: &[String],
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    for path in paths {
        // A path is a file name, never a pattern that could match others.
        let args = ["--literal-pathspecs", "add", "--intent-to-add", "--", path];
        let output = runner.run_with_env("git", &args, root, env)?;

        if !output.success() {
            return Err(
                format!("Failed to intent-to-add for '{}': {}", path, output.stderr).into(),
            );
        }
    }

    let count = paths.len();
    let noun = if count == 1 { "file" } else { "files" };
    Ok(format!(
        "Marked {count} {noun} as intent-to-add. They are now visible to `git_list_patches`."
    )
    .into())
}

#[cfg(test)]
#[path = "add_intent_tests.rs"]
mod tests;
