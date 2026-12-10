use camino::Utf8Path;
use ignore::gitignore::Gitignore;
use jp_tool::{AccessPolicy, Capability, Context};
use serde::Deserialize;

use super::{
    revision::{Revision, git_path},
    utils::{authorize, authorize_entry, is_suppressed, resolve_workspace_path, suppressed_note},
};
use crate::util::{ToolResult, error};

/// An inclusive 1-based line range to read.
///
/// An unset `start_line` defaults to the first line; an unset `end_line`
/// defaults to the last line.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LineRange {
    start_line: Option<usize>,
    end_line: Option<usize>,
}

pub(crate) async fn fs_read_file(
    ctx: &Context,
    suppress: &Gitignore,
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
    ranges: Option<Vec<LineRange>>,
) -> ToolResult {
    let resolved = match resolve_workspace_path(&ctx.root, &path, ctx.access.as_ref()) {
        Ok(r) => r,
        Err(msg) => return error(msg),
    };
    if let Err(msg) = authorize(ctx.access.as_ref(), Capability::Read, &resolved) {
        return error(msg);
    }
    // Matched on both forms: the canonical one so a symlink cannot dodge a
    // pattern naming its target, and the caller's own spelling so a pattern
    // naming the link closes that route too.
    if is_suppressed(suppress, &[&resolved.relative, &resolved.lexical]) {
        return error(suppressed_note(resolved.relative.as_str()));
    }
    let absolute_path = resolved.absolute;
    if !absolute_path.exists() {
        return error("File not found.");
    } else if !absolute_path.is_file() {
        return error("Path is not a file.");
    }

    let ext = absolute_path.extension().unwrap_or_default();
    let contents = std::fs::read_to_string(&absolute_path)?;

    render(ext, &contents, start_line, end_line, ranges)
}

/// Read `path` as `revision` holds it.
///
/// The access policy and `suppress` are checked against the normalized path.
/// Symlinks are not followed at a revision, so the path has no other form to
/// check.
pub(crate) fn fs_read_file_at(
    revision: &Revision<'_>,
    access: Option<&AccessPolicy>,
    suppress: &Gitignore,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    ranges: Option<Vec<LineRange>>,
) -> ToolResult {
    let path = match git_path(path) {
        Ok(path) => path,
        Err(message) => return error(message),
    };
    let relative = Utf8Path::new(&path);

    // Not a directory: a directory has no contents of its own to read.
    if let Err(message) = authorize_entry(access, Capability::Read, relative, false) {
        return error(message);
    }
    if is_suppressed(suppress, &[relative]) {
        return error(suppressed_note(&path));
    }

    let tracked = revision.tracked_files()?;
    let Some(file) = tracked.iter().find(|file| file.path == path) else {
        let directory = format!("{path}/");
        let reason = if tracked.iter().any(|file| file.path.starts_with(&directory)) {
            "is not a file"
        } else {
            "does not exist"
        };
        return error(format!(
            "`{path}` {reason} at revision `{}`.",
            revision.name()
        ));
    };

    let contents = revision.read_blobs(&[&file.oid])?.concat();
    let ext = relative.extension().unwrap_or_default();

    render(ext, &contents, start_line, end_line, ranges)
}

/// Number each line of `contents` within the requested ranges, in a code block
/// tagged `ext`.
///
/// The ranges are either `start_line` and `end_line`, or `ranges`, not both.
fn render(
    ext: &str,
    contents: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    ranges: Option<Vec<LineRange>>,
) -> ToolResult {
    let lines = contents.split('\n').collect::<Vec<_>>();
    let count = lines.len();

    let spans = match ranges {
        None => resolve_range(
            LineRange {
                start_line,
                end_line,
            },
            contents,
            count,
        )
        .map(|span| vec![span]),
        Some(_) if start_line.is_some() || end_line.is_some() => {
            Err("Pass either `start_line` and `end_line`, or `ranges`, not both.".to_owned())
        }
        Some(ranges) if ranges.is_empty() => Err("`ranges` must not be empty.".to_owned()),
        Some(ranges) => ranges
            .into_iter()
            .enumerate()
            .map(|(index, range)| {
                resolve_range(range, contents, count)
                    .map_err(|msg| format!("`ranges[{index}]`: {msg}"))
            })
            .collect(),
    };
    let spans = match spans {
        Ok(spans) => merge_spans(spans),
        Err(msg) => return error(msg),
    };

    // Spans are sorted and non-overlapping, so the last span has the highest
    // end line.
    let last_end = spans.last().map_or(count, |&(_, end)| end);
    let width = last_end.to_string().len();

    // Number every line with its absolute position so the model can feed a
    // range straight back to this tool (or to the line-addressed git tools).
    let mut body = vec![];
    for (span_index, &(start, end)) in spans.iter().enumerate() {
        if span_index > 0 {
            body.push(format!("... (skipped to line #{start}) ..."));
        }
        for (line_index, line) in lines.iter().enumerate().take(end).skip(start - 1) {
            body.push(format!("{num:>width$}: {line}", num = line_index + 1));
        }
    }

    if last_end < count {
        body.push(format!("... (truncated after line #{last_end}) ..."));
    }
    let body = body.join("\n");

    Ok(indoc::formatdoc! {"
        ```{ext}
        {body}
        ```
    "}
    .into())
}

/// Validate `range` against `contents` and resolve omitted bounds to `1` and
/// `count`.
fn resolve_range(range: LineRange, contents: &str, count: usize) -> Result<(usize, usize), String> {
    let LineRange {
        start_line,
        end_line,
    } = range;

    if start_line.is_some_and(|v| v > end_line.unwrap_or(usize::MAX)) {
        return Err("`start_line` must be less than or equal to `end_line`.".to_owned());
    } else if start_line.is_some_and(|v| v == 0) {
        return Err("`start_line` must be greater than 0.".to_owned());
    } else if end_line.is_some_and(|v| v == 0) {
        return Err("`end_line` must be greater than 0.".to_owned());
    } else if start_line.is_some_and(|v| v > contents.lines().count()) {
        return Err(format!(
            "`start_line` is greater than the number of lines in the file ({count})."
        ));
    }

    Ok((
        start_line.unwrap_or(1),
        end_line.unwrap_or(count).min(count),
    ))
}

/// Sort `spans` and merge overlapping or adjacent spans so no line is printed
/// twice.
fn merge_spans(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort_unstable();

    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

#[cfg(test)]
#[path = "read_file_tests.rs"]
mod tests;
