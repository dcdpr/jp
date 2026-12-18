use std::{collections::HashSet, fmt::Write};

use camino::Utf8Path;
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde_json::{Map, Value};

use super::{
    attributes::generated_paths,
    fold::{
        ChangedFile, Folded, attribute_paths, fold_generated, generated_label,
        keep_renames_from_visible, unfold_requested,
    },
};
use crate::{
    Result,
    util::{OneOrMany, ToolResult, error},
};

/// Maximum number of diff lines to show per file before truncation.
const MAX_LINES_PER_FILE: usize = 50;

/// Which changes to include in the diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffStatus {
    /// Staged changes only (HEAD vs index).
    Staged,
    /// Unstaged changes only (index vs working tree).
    Unstaged,
}

impl DiffStatus {
    pub(super) fn parse(s: &str) -> std::result::Result<Self, String> {
        match s {
            "staged" => Ok(Self::Staged),
            "unstaged" => Ok(Self::Unstaged),
            other => Err(format!(
                "Invalid diff status '{other}', expected 'staged' or 'unstaged'"
            )),
        }
    }
}

/// A single file's section from a unified diff.
struct FileDiff {
    path: String,

    /// Source path for a renamed or copied file.
    source: Option<String>,

    /// Whether this section can be folded when its file is generated.
    ///
    /// `false` for combined diffs (`diff --cc`, `diff --combined`), `* Unmerged
    /// path` notes, and leading text before any diff header.
    /// Merge conflicts are never folded.
    foldable: bool,

    text: String,
    line_count: usize,
}

impl FileDiff {
    fn new(path: String, source: Option<String>, foldable: bool) -> Self {
        Self {
            path,
            source,
            foldable,
            text: String::new(),
            line_count: 0,
        }
    }

    fn push_line(&mut self, line: &str) {
        if self.line_count > 0 {
            self.text.push('\n');
        }
        self.text.push_str(line);
        self.line_count += 1;
    }
}

impl ChangedFile for FileDiff {
    fn path(&self) -> &str {
        &self.path
    }

    fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

fn git_diff_impl<R: ProcessRunner>(
    root: &Utf8Path,
    paths: &[String],
    status: DiffStatus,
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    // The trailing `--` is required to disambiguate paths from revspecs.
    // Without it, deleted-file paths trigger
    //   fatal: <path>: no such path in the working tree.
    // because git tries to resolve them against the working tree first.
    let mut args = match status {
        DiffStatus::Staged => vec![
            "diff-index",
            "--cached",
            "--ita-invisible-in-index",
            "-p",
            "HEAD",
            "--",
        ],
        DiffStatus::Unstaged => vec!["diff-files", "-p", "--"],
    };

    let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    args.extend(path_refs);

    let output = runner.run_with_env("git", &args, root, env)?;

    // A non-zero exit must surface as an error. Without this check, a git
    // failure with empty stdout falls through to "No changes." below and
    // silently swallows whatever git wrote to stderr.
    if !output.status.is_success() {
        return error(format!("git diff failed: {}", output.stderr.trim()));
    }

    let diff = output.stdout.trim();
    if diff.is_empty() {
        return Ok("No changes.".into());
    }

    let files = split_into_files(diff);
    let generated = match foldable_paths(root, &files, paths, runner, env)? {
        Ok(generated) => generated,
        Err(message) => return error(message),
    };

    Ok(format_diff(&files, &generated, MAX_LINES_PER_FILE).into())
}

/// Format per-file diffs, with per-file truncation.
///
/// Each file's diff is capped at `max_lines_per_file`.
/// Truncated files get a note directing the user to `git_diff_file` for the
/// full per-file diff.
/// Files in `generated` are folded into summary lines and their diffs omitted.
fn format_diff(
    files: &[FileDiff],
    generated: &HashSet<String>,
    max_lines_per_file: usize,
) -> String {
    if files.is_empty() {
        return "No changes.".to_string();
    }

    let listed = fold_generated(files, generated);
    let mut result = String::new();
    let mut any_truncated = false;

    // File summary
    let _ = writeln!(result, "Changed files:");
    for entry in &listed {
        match entry {
            Folded::File(f) if f.line_count > max_lines_per_file => {
                let _ = writeln!(
                    result,
                    "  {} ({} lines, truncated to {})",
                    f.path, f.line_count, max_lines_per_file
                );
            }
            Folded::File(f) => {
                let _ = writeln!(result, "  {} ({} lines)", f.path, f.line_count);
            }
            Folded::Generated(files) => {
                let _ = writeln!(result, "  {}", summarize_generated(files));
            }
        }
    }

    // Per-file diffs for non-folded files.
    for entry in &listed {
        let Folded::File(f) = entry else {
            continue;
        };
        result.push('\n');

        if f.line_count <= max_lines_per_file {
            let _ = write!(result, "```diff\n{}\n```", f.text.trim_end());
        } else {
            any_truncated = true;
            let truncated: String = f
                .text
                .lines()
                .take(max_lines_per_file)
                .collect::<Vec<_>>()
                .join("\n");
            let _ = write!(result, "```diff\n{}\n```", truncated.trim_end());
            let _ = write!(
                result,
                "\n[Truncated {}/{} lines for `{}`. Use `git_diff_file` with `paths: [\"{}\"]` to \
                 see the full diff.]",
                max_lines_per_file, f.line_count, f.path, f.path
            );
        }
    }

    if any_truncated {
        result.push_str(
            "\n\nSome files were truncated. Use `git_diff_file` with `paths` set to the files of \
             interest to see their full diff (with optional `pattern` for searching).",
        );
    }

    result
}

/// Format the summary line for a group of folded generated files.
fn summarize_generated(files: &[&FileDiff]) -> String {
    let (label, mut notes) = generated_label(files);
    let line_count: usize = files.iter().map(|file| file.line_count).sum();
    notes.push(format!("{line_count} lines"));

    format!("{label} ({})", notes.join(", "))
}

/// Diff output with unrequested generated files removed.
pub(super) struct FilteredDiff {
    pub diff: String,

    /// One summary line per folded entry, empty when nothing was removed.
    pub summaries: Vec<String>,
}

impl FilteredDiff {
    /// Format the note listing omitted generated files, or `None` if none were
    /// omitted.
    pub fn note(&self) -> Option<String> {
        if self.summaries.is_empty() {
            return None;
        }

        Some(format!(
            "[Omitted generated files: {}. Pass a path covering only generated files to see their \
             diff.]",
            self.summaries.join("; ")
        ))
    }
}

/// Remove generated files marked in `.gitattributes` from `diff`, keeping files
/// explicitly matched by `requested` (see [`unfold_requested`]).
///
/// Combined diff sections (`diff --cc`, `diff --combined`) and `* Unmerged
/// path` notes are always kept.
///
/// Returns `Err` when invoking git fails, and `Ok(Err(message))` when `git
/// check-attr` exits non-zero.
pub(super) fn omit_generated<R: ProcessRunner>(
    root: &Utf8Path,
    diff: &str,
    requested: &[impl AsRef<str>],
    runner: &R,
    env: &[(&str, &str)],
) -> Result<std::result::Result<FilteredDiff, String>> {
    let files = split_into_files(diff);
    let generated = match foldable_paths(root, &files, requested, runner, env)? {
        Ok(generated) => generated,
        Err(message) => return Ok(Err(message)),
    };

    if generated.is_empty() {
        return Ok(Ok(FilteredDiff {
            diff: diff.to_owned(),
            summaries: vec![],
        }));
    }

    let mut kept = Vec::new();
    let mut summaries = Vec::new();
    for entry in fold_generated(&files, &generated) {
        match entry {
            Folded::File(file) => kept.push(file.text.as_str()),
            Folded::Generated(files) => summaries.push(summarize_generated(&files)),
        }
    }

    Ok(Ok(FilteredDiff {
        diff: kept.join("\n"),
        summaries,
    }))
}

/// Return the subset of `files` eligible for folding.
///
/// Starts with paths marked `linguist-generated` in `.gitattributes`, then
/// excludes renames from non-generated paths, paths explicitly matched by
/// `requested` (see [`unfold_requested`]), and non-foldable sections.
///
/// Returns `Err` when invoking git fails, and `Ok(Err(message))` when `git
/// check-attr` exits non-zero.
fn foldable_paths<R: ProcessRunner>(
    root: &Utf8Path,
    files: &[FileDiff],
    requested: &[impl AsRef<str>],
    runner: &R,
    env: &[(&str, &str)],
) -> Result<std::result::Result<HashSet<String>, String>> {
    let changed: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut generated = match generated_paths(root, &attribute_paths(files), runner, env)? {
        Ok(generated) => generated,
        Err(message) => return Ok(Err(message)),
    };
    keep_renames_from_visible(files, &mut generated);
    unfold_requested(requested, &changed, &mut generated);

    for file in files.iter().filter(|file| !file.foldable) {
        generated.remove(&file.path);
    }

    Ok(Ok(generated))
}

/// Split a unified diff into per-file sections.
///
/// A section starts at a `diff --git`, `diff --cc`, or `diff --combined`
/// header, or at an `* Unmerged path` note.
fn split_into_files(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();

    for line in diff.lines() {
        if let Some(file) = section_start(line) {
            files.push(file);
        } else if files.is_empty() {
            // Keep text before the first diff header in its own non-foldable
            // section.
            files.push(FileDiff::new(String::new(), None, false));
        }

        if let Some(file) = files.last_mut() {
            file.push_line(line);
        }
    }

    files
}

/// Start a new [`FileDiff`] if `line` begins a diff section, or return `None`
/// if it continues the current section.
fn section_start(line: &str) -> Option<FileDiff> {
    if line.starts_with("diff --git ") {
        return Some(FileDiff::new(
            extract_path(line),
            extract_source(line),
            true,
        ));
    }

    let path = line
        .strip_prefix("diff --cc ")
        .or_else(|| line.strip_prefix("diff --combined "))
        .or_else(|| line.strip_prefix("* Unmerged path "))?;

    Some(FileDiff::new(path.to_owned(), None, false))
}

/// Return the `a/` source path from a `diff --git a/old b/new` header when it
/// differs from the `b/` destination path.
fn extract_source(diff_header: &str) -> Option<String> {
    let (old, new) = diff_header
        .strip_prefix("diff --git a/")?
        .rsplit_once(" b/")?;

    (old != new).then(|| old.to_owned())
}

/// Extract the file path from a `diff --git a/path b/path` line.
fn extract_path(diff_header: &str) -> String {
    // Take the b/ side (the destination path).
    diff_header
        .rsplit_once(" b/")
        .map_or_else(|| diff_header.to_string(), |(_, p)| p.to_string())
}

pub(crate) async fn git_diff(
    root: &Utf8Path,
    paths: Option<OneOrMany<String>>,
    status: String,
    options: &Map<String, Value>,
) -> ToolResult {
    let status = DiffStatus::parse(&status)?;
    let paths = paths.unwrap_or_default();
    let env = super::env_from_options(options);
    git_diff_impl(root, &paths, status, &SystemProcessRunner, &env)
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
