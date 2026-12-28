use std::{cmp::min, collections::HashSet};

use camino::Utf8Path;
use jp_process::{ProcessOutput, ProcessRunner, SystemProcessRunner};
use serde::Serialize;
use serde_json::{Map, Value};

use super::{
    attributes::generated_paths,
    fold::{Folded, fold_generated, generated_label},
    hunk::{UNMERGED_MESSAGE, hunk_id, is_unmerged, split_hunks},
    unmerged_paths,
};
use crate::{
    to_simple_xml_with_root,
    util::{OneOrMany, ToolResult, error},
};

#[derive(Debug, Serialize)]
struct Patch {
    path: String,
    id: String,
    diff: String,
}

#[derive(Debug, Serialize)]
struct Warning {
    message: String,
}

#[derive(Serialize)]
struct Output {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<Warning>,

    /// One summary line per group of generated files omitted from `patches`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    generated: Vec<String>,

    /// Named for one element, as the XML lists each patch under this tag.
    #[serde(rename = "patch")]
    patches: Vec<Patch>,
}

pub(crate) fn git_list_patches(
    root: &Utf8Path,
    files: Option<OneOrMany<String>>,
    options: &Map<String, Value>,
) -> ToolResult {
    let env = super::env_from_options(options);
    git_list_patches_impl(root, files, &SystemProcessRunner, &env)
}

/// Discover all files with unstaged changes via `git diff-files --name-only`.
fn discover_changed_files<R: ProcessRunner>(
    root: &Utf8Path,
    runner: &R,
    env: &[(&str, &str)],
) -> Result<Vec<String>, std::io::Error> {
    // `-z` prints paths verbatim; line-based output escapes non-ASCII names.
    let output = runner.run_with_env("git", &["diff-files", "--name-only", "-z"], root, env)?;
    let mut files: Vec<String> = output
        .stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();

    // Git prints a conflicted path twice in a row.
    files.dedup();
    Ok(files)
}

fn git_list_patches_impl<R: ProcessRunner>(
    root: &Utf8Path,
    files: Option<OneOrMany<String>>,
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    // Explicitly requested files are always listed; only auto-discovered files
    // are filtered for generated attributes.
    let (files, generated) = if let Some(files) = files {
        (files.into_vec(), vec![])
    } else {
        let changed = discover_changed_files(root, runner, env)?;
        let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
        let mut generated = match generated_paths(root, &paths, runner, env)? {
            Ok(generated) => generated,
            Err(message) => return error(message),
        };

        // Never fold a conflicted file, even if it is marked generated.
        for path in unmerged_paths(root, runner, env)? {
            generated.remove(&path);
        }
        split_generated(&changed, &generated)
    };

    let mut patches = vec![];
    let mut warnings = vec![];

    for path in files {
        let path = path.trim();

        let ProcessOutput {
            stdout,
            stderr,
            status,
        } = runner.run_with_env(
            "git",
            &["diff-files", "-p", "--minimal", "--unified=0", "--", path],
            root,
            env,
        )?;

        if !status.is_success() {
            warnings.push(Warning {
                message: format!("Failed to list patches for '{path}': {stderr}"),
            });

            continue;
        }

        if is_unmerged(&stdout) {
            warnings.push(Warning {
                message: format!("{path}: {UNMERGED_MESSAGE}"),
            });

            continue;
        }

        // See: <https://www.gnu.org/software/diffutils/manual/diffutils.html#Detailed-Unified>
        let hunks = split_hunks(&stdout);
        if hunks.is_empty() {
            if stdout.is_empty() && !root.join(path).exists() {
                warnings.push(Warning {
                    message: format!("File not found: {path}"),
                });
            }

            // No changes for this file.
            continue;
        }

        // Read the index (staged) version for context lines. This avoids
        // showing working-tree changes from other hunks as misleading
        // context, which confused patch application.
        let index_content = runner
            .run_with_env("git", &["show", &format!(":{path}")], root, env)
            .ok()
            .filter(|o| o.status.is_success())
            .map_or_default(|o| o.stdout);
        let source_lines: Vec<_> = index_content.lines().collect();

        for hunk_with_header in hunks {
            patches.push(Patch {
                path: path.to_string(),
                id: hunk_id(&hunk_with_header),
                diff: pretty_print_diff(&hunk_with_header, &source_lines),
            });
        }
    }

    if warnings.is_empty() && generated.is_empty() {
        to_simple_xml_with_root(&patches, "patches").map(Into::into)
    } else {
        let output = Output {
            warnings,
            generated,
            patches,
        };
        to_simple_xml_with_root(&output, "patches").map(Into::into)
    }
}

/// Partition `changed` into files to list and summary lines for folded groups
/// in `generated`.
fn split_generated(changed: &[String], generated: &HashSet<String>) -> (Vec<String>, Vec<String>) {
    let mut listed = Vec::new();
    let mut folded = Vec::new();
    for entry in fold_generated(changed, generated) {
        match entry {
            Folded::File(path) => listed.push(path.clone()),
            Folded::Generated(files) => {
                let (label, notes) = generated_label(&files);
                folded.push(format!("{label} ({})", notes.join(", ")));
            }
        }
    }

    (listed, folded)
}

/// Pretty print a git diff hunk with numbered change lines.
///
/// Context lines (from the source file) get padding to align with the `[N] `
/// prefix on diff lines.
/// Actual diff lines (`-`/`+`) are prefixed with `[N]` where N is a sequential
/// index used by `git_stage_patch_lines` to select individual lines for
/// staging.
fn pretty_print_diff(hunk_with_header: &str, source_lines: &[&str]) -> String {
    // Parse the header to find coordinates.
    let parts: Vec<_> = hunk_with_header.split_whitespace().collect();

    // Use old-file coordinates since context comes from the index.
    let old_file_part = parts.iter().find(|p| p.starts_with('-')).unwrap_or(&"-0,0");
    let coords: Vec<_> = old_file_part.trim_start_matches('-').split(',').collect();

    let start_line: usize = coords[0].parse().unwrap_or(0);
    let count: usize = if coords.len() > 1 {
        coords[1].parse().unwrap_or(0)
    } else {
        1
    };

    // Count diff lines (everything after the header line) to determine the
    // padding width for alignment.
    let diff_line_count = hunk_with_header.lines().skip(1).count();
    let max_index = diff_line_count.saturating_sub(1);
    let index_prefix_width = format!("[{max_index}] ").len();

    // Context boundaries depend on whether this hunk removes old lines.
    let (ctx_before_end, ctx_after_start) = if count == 0 {
        // Pure insertion after old line `start_line`.
        // Context before includes up to and including that line.
        (start_line, start_line)
    } else {
        // Removal/replacement: lines start_line..start_line+count are affected.
        let first_affected = start_line.saturating_sub(1); // 0-indexed
        (first_affected, first_affected + count)
    };

    let ctx_before_start = ctx_before_end.saturating_sub(3);
    let ctx_after_end = min(source_lines.len(), ctx_after_start + 3);

    let mut result = String::new();
    let mut line_index = 0;

    // Pre-context.
    for i in ctx_before_start..ctx_before_end {
        if let Some(line) = source_lines.get(i) {
            push_context_line(&mut result, line, index_prefix_width);
        }
    }

    // Actual changes — number each `-`/`+` line. Skip the first line
    // (the `@@ ...` header).
    for line in hunk_with_header.lines().skip(1) {
        let prefix = format!("[{line_index}] ");
        let padding = index_prefix_width - prefix.len();
        result.push_str(&" ".repeat(padding));
        result.push_str(&prefix);
        result.push_str(line);
        result.push('\n');
        line_index += 1;
    }

    // Post-context.
    for i in ctx_after_start..ctx_after_end {
        if let Some(line) = source_lines.get(i) {
            push_context_line(&mut result, line, index_prefix_width);
        }
    }

    result.trim_end().to_string()
}

fn push_context_line(result: &mut String, line: &str, index_prefix_width: usize) {
    // Pad to align with `[N] -` / `[N] +` prefixed diff lines.
    result.push_str(&" ".repeat(index_prefix_width));
    result.push(' ');
    result.push_str(line);
    result.push('\n');
}

#[cfg(test)]
#[path = "list_patches_tests.rs"]
mod tests;
