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

/// Resolution strategy for conflicted paths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Take {
    /// Use the edited working-tree file (or stage deletion if the file is
    /// absent).
    #[default]
    Merged,

    /// Take the `ours` side unchanged (during a rebase, the upstream plus
    /// already-replayed commits).
    Ours,

    /// Take the `theirs` side unchanged (during a rebase, the commit being
    /// replayed).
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
            format_path_list(&unmerged),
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
                "Conflict markers remain in: {}. Remove them first, or set `take` to `ours` or \
                 `theirs`.",
                marked.join(", ")
            ));
        }
    }

    // `--all` stages a deleted working-tree path as removed, resolving
    // modify/delete conflicts. `--literal-pathspecs` prevents glob-like
    // filenames (such as `[ab].rs`) from matching other files.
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
        format_path_list(&remaining),
    )
    .into())
}

/// Read `path`, returning an empty buffer if the file does not exist.
fn read_if_present(path: &Utf8Path) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        result => result,
    }
}

/// Return `true` if `content` contains a git conflict marker line (`<<<<<<< `,
/// `||||||| `, or `>>>>>>> `).
///
/// Bare `=======` lines are ignored because they also appear as Markdown and
/// reStructuredText heading underlines, and genuine conflicts always include
/// the opening and closing markers.
fn has_conflict_markers(content: &[u8]) -> bool {
    content.split(|byte| *byte == b'\n').any(|line| {
        [b"<<<<<<< ", b"||||||| ", b">>>>>>> "]
            .iter()
            .any(|marker| line.starts_with(*marker))
    })
}

fn format_path_list(paths: &[String]) -> String {
    if paths.is_empty() {
        return "none".to_owned();
    }

    paths.join(", ")
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
