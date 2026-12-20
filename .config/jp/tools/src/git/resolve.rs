use std::{fs, io};

use camino::Utf8Path;
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Streams, env_from_options, unmerged_paths};
use crate::{
    to_simple_xml_with_root,
    util::{OneOrMany, ToolResult, error},
};

/// Which content a conflicted path is resolved to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Take {
    /// The working-tree file as it is, after its conflicts were edited out.
    /// A missing file resolves the path as deleted.
    #[default]
    Merged,

    /// The `ours` side whole: during a rebase, the upstream with the commits
    /// already replayed onto it.
    Ours,

    /// The `theirs` side whole: during a rebase, the commit being replayed.
    Theirs,
}

pub(crate) async fn git_resolve(
    root: &Utf8Path,
    paths: OneOrMany<String>,
    take: Take,
    options: &Map<String, Value>,
) -> ToolResult {
    let env = env_from_options(options);
    git_resolve_impl(root, &paths, take, &SystemProcessRunner, &env)
}

fn git_resolve_impl<R: ProcessRunner>(
    root: &Utf8Path,
    paths: &[String],
    take: Take,
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    if paths.is_empty() {
        return error("No paths given to resolve.");
    }

    let unmerged = unmerged_paths(root, runner, env)?;
    let not_in_conflict: Vec<&str> = paths
        .iter()
        .filter(|path| !unmerged.contains(path))
        .map(String::as_str)
        .collect();
    if !not_in_conflict.is_empty() {
        return error(format!(
            "Not in conflict: {}. Paths with unresolved conflicts: {}.",
            not_in_conflict.join(", "),
            list_or_none(&unmerged),
        ));
    }

    let side = match take {
        Take::Merged => None,
        Take::Ours => Some("--ours"),
        Take::Theirs => Some("--theirs"),
    };

    if let Some(side) = side {
        let mut args = vec!["--literal-pathspecs", "checkout", side, "--"];
        args.extend(paths.iter().map(String::as_str));

        let output = runner.run_with_env("git", &args, root, env)?;
        if !output.success() {
            return to_simple_xml_with_root(&Streams::from(&output), "git_resolve").map(Into::into);
        }
    } else {
        let mut marked = vec![];
        for path in paths {
            if has_conflict_markers(&read_if_present(&root.join(path))?) {
                marked.push(path.as_str());
            }
        }
        if !marked.is_empty() {
            return error(format!(
                "Conflict markers remain in: {}. Edit them out first, or set `take` to keep one \
                 side whole.",
                marked.join(", ")
            ));
        }
    }

    // `--all` stages a path missing from the working tree as deleted, which is
    // how a modify/delete conflict is resolved to the deletion. Literal
    // pathspecs keep a conflicted file named like a pattern, such as
    // `[ab].rs`, from staging the other files it would match.
    let mut args = vec!["--literal-pathspecs", "add", "--all", "--"];
    args.extend(paths.iter().map(String::as_str));

    let output = runner.run_with_env("git", &args, root, env)?;
    if !output.success() {
        return to_simple_xml_with_root(&Streams::from(&output), "git_resolve").map(Into::into);
    }

    let remaining: Vec<String> = unmerged
        .into_iter()
        .filter(|path| !paths.contains(path))
        .collect();

    Ok(format!(
        "Resolved: {}. Unresolved conflicts remaining: {}.",
        paths.join(", "),
        list_or_none(&remaining),
    )
    .into())
}

/// Read the file at `path`, or nothing if there is none.
fn read_if_present(path: &Utf8Path) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        result => result,
    }
}

/// Whether `content` holds a line git writes to open a conflict, to start its
/// common-ancestor section, or to close it.
///
/// A bare `=======` line is not counted, because it is also a markdown or
/// reStructuredText heading underline, and a file still in conflict has the
/// other markers around it.
fn has_conflict_markers(content: &[u8]) -> bool {
    content.split(|byte| *byte == b'\n').any(|line| {
        [b"<<<<<<< ", b"||||||| ", b">>>>>>> "]
            .iter()
            .any(|marker| line.starts_with(*marker))
    })
}

fn list_or_none(paths: &[String]) -> String {
    if paths.is_empty() {
        return "none".to_owned();
    }

    paths.join(", ")
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
