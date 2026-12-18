use std::{collections::HashSet, fmt::Write, slice};

use camino::Utf8Path;
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde_json::{Map, Value};

use super::{
    attributes::generated_paths,
    env_from_options,
    fold::{
        ChangedFile, Folded, attribute_paths, fold_generated, generated_label,
        keep_renames_from_visible, unfold_requested,
    },
};
use crate::{
    to_list_with_root,
    util::{OneOrMany, ToolResult, error},
};

/// Maximum number of untracked files to list before truncating.
///
/// Tracked changes are always shown in full; only the untracked listing is
/// capped, so a large untracked directory (e.g. non-ignored build output) can't
/// bury the tracked edits this guard exists to surface.
const MAX_UNTRACKED: usize = 500;

/// A single entry from `git status --porcelain`.
#[derive(Debug, PartialEq)]
struct StatusEntry {
    /// The two-character XY status code (e.g. `" M"`, `"??"`, `"A "`).
    code: String,
    /// The path, or `old -> new` for renames and copies.
    path: String,
}

impl StatusEntry {
    /// Return `true` if this entry represents an unmerged conflict.
    fn is_unmerged(&self) -> bool {
        matches!(
            self.code.as_str(),
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU"
        )
    }
}

impl ChangedFile for StatusEntry {
    /// Return the destination path for a rename or copy, or the entry's path
    /// otherwise.
    fn path(&self) -> &str {
        self.path
            .rsplit_once(" -> ")
            .map_or(&self.path, |(_, new)| new)
    }

    fn source(&self) -> Option<&str> {
        self.path.rsplit_once(" -> ").map(|(old, _)| old)
    }
}

pub(crate) async fn git_status(
    root: &Utf8Path,
    paths: Option<OneOrMany<String>>,
    options: &Map<String, Value>,
) -> ToolResult {
    let paths = paths.unwrap_or_default();
    let env = env_from_options(options);
    git_status_impl(root, &paths, &SystemProcessRunner, &env)
}

fn git_status_impl<R: ProcessRunner>(
    root: &Utf8Path,
    paths: &[String],
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    // `core.quotePath=false` keeps non-ASCII paths readable instead of
    // octal-escaped. `--untracked-files=all` expands untracked directories to
    // individual files (the default collapses them to `dir/`), so the guard
    // reports the actual paths an assistant needs to rule out local edits.
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "status",
        "--porcelain",
        "--untracked-files=all",
    ];
    if !paths.is_empty() {
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
    }

    let output = runner.run_with_env("git", &args, root, env)?;

    if !output.status.is_success() {
        return error(format!("git status failed: {}", output.stderr.trim()));
    }

    let entries = parse_status(&output.stdout);
    let changed: Vec<&str> = entries.iter().map(ChangedFile::path).collect();
    let mut generated = match generated_paths(root, &attribute_paths(&entries), runner, env)? {
        Ok(generated) => generated,
        Err(message) => return error(message),
    };
    keep_renames_from_visible(&entries, &mut generated);
    unfold_requested(paths, &changed, &mut generated);

    // Never fold unmerged conflict entries, even if the file is marked
    // generated.
    for entry in entries.iter().filter(|e| e.is_unmerged()) {
        generated.remove(entry.path());
    }

    Ok(format_status(entries, &generated, !paths.is_empty()).into())
}

/// Parse `git status --porcelain` v1 output into per-file entries.
///
/// Each line is `XY<space>PATH`, where `XY` is the two-character status code
/// and `PATH` is `old -> new` for renames and copies.
fn parse_status(stdout: &str) -> Vec<StatusEntry> {
    stdout
        .lines()
        .filter_map(|line| {
            // Shortest valid line is `XY P` (code, space, one path char).
            if line.len() < 4 {
                return None;
            }
            let (code, rest) = line.split_at(2);
            Some(StatusEntry {
                code: code.to_string(),
                // Strip exactly the one separator space after the XY code; a
                // path that itself begins with spaces must survive intact.
                path: rest.strip_prefix(' ').unwrap_or(rest).to_string(),
            })
        })
        .collect()
}

/// Render `entries` as XML, folding paths in `generated`.
///
/// Tracked changes are listed first in full.
/// Entries containing only untracked files are capped at [`MAX_UNTRACKED`].
/// When `filtered` is `true` and `entries` is empty, reports that no files
/// changed under the requested paths instead of reporting a clean working tree.
fn format_status(
    mut entries: Vec<StatusEntry>,
    generated: &HashSet<String>,
    filtered: bool,
) -> String {
    if entries.is_empty() {
        let message = if filtered {
            "No changes under the given paths."
        } else {
            "Working tree clean."
        };
        return message.to_owned();
    }

    // A stable sort, so each group keeps git's order.
    entries.sort_by_key(|e| e.code == "??");

    let mut shown = Vec::new();
    let mut untracked_shown = 0;
    let mut withheld = 0;
    for entry in fold_generated(&entries, generated) {
        let files: &[&StatusEntry] = match &entry {
            Folded::File(file) => slice::from_ref(file),
            Folded::Generated(files) => files,
        };

        if files.iter().all(|e| e.code == "??") {
            if untracked_shown == MAX_UNTRACKED {
                withheld += files.len();
                continue;
            }
            untracked_shown += 1;
        }

        shown.push(match &entry {
            Folded::File(e) => format!("{} ({})", e.path, describe(&e.code)),
            Folded::Generated(files) => summarize_generated(files),
        });
    }

    let mut out = to_list_with_root(shown, "git_status");

    // Below the block: a count of what was withheld is not one of the entries,
    // and a reader scanning the bullets for a path would have to skip it.
    if withheld > 0 {
        let _ = write!(
            out,
            "\n\n{withheld} more untracked files not shown (output truncated)."
        );
    }

    out
}

/// Format the summary line for a group of folded generated files.
///
/// Shows the shared status when all files have the same status code; otherwise
/// shows the counts of staged, unstaged, and untracked files.
fn summarize_generated(files: &[&StatusEntry]) -> String {
    let (label, mut notes) = generated_label(files);
    match files {
        [first, rest @ ..] if rest.iter().all(|e| e.code == first.code) => {
            notes.push(describe(&first.code));
        }
        _ => notes.extend(status_counts(files)),
    }

    format!("{label} ({})", notes.join(", "))
}

/// Format non-zero `N staged`, `N unstaged`, and `N untracked` counts for
/// `files`.
///
/// An entry changed in both the index and the working tree counts as both
/// staged and unstaged.
fn status_counts(files: &[&StatusEntry]) -> Vec<String> {
    let tracked = || files.iter().filter(|e| e.code != "??");
    let changed_in = |column: usize| {
        tracked()
            .filter(|e| e.code.as_bytes().get(column).is_some_and(|c| *c != b' '))
            .count()
    };
    let untracked = files.len() - tracked().count();

    [
        (changed_in(0), "staged"),
        (changed_in(1), "unstaged"),
        (untracked, "untracked"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, state)| format!("{count} {state}"))
    .collect()
}

/// Decode a porcelain XY status code into a human-readable description.
///
/// The index (staged) and worktree (unstaged) columns are reported separately,
/// so `MM` becomes "modified, staged; modified, unstaged".
fn describe(code: &str) -> String {
    if code == "??" {
        return "untracked".to_string();
    }
    if code == "!!" {
        return "ignored".to_string();
    }

    let mut chars = code.chars();
    let index = chars.next().unwrap_or(' ');
    let worktree = chars.next().unwrap_or(' ');

    let mut parts = Vec::new();
    if let Some(word) = describe_char(index) {
        parts.push(format!("{word}, staged"));
    }
    if let Some(word) = describe_char(worktree) {
        parts.push(format!("{word}, unstaged"));
    }

    if parts.is_empty() {
        code.trim().to_string()
    } else {
        parts.join("; ")
    }
}

fn describe_char(c: char) -> Option<&'static str> {
    match c {
        'M' => Some("modified"),
        'A' => Some("added"),
        'D' => Some("deleted"),
        'R' => Some("renamed"),
        'C' => Some("copied"),
        'U' => Some("unmerged"),
        'T' => Some("type changed"),
        _ => None,
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
