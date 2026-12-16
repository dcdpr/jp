use ignore::gitignore::Gitignore;
use jp_tool::{AccessPolicy, Capability};
use serde::Deserialize;

use super::{
    source::{Kind, Source},
    utils::{authorize_entry, is_suppressed, suppressed_note},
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

/// Read the file `path` names in `source`, if the tool may return it.
///
/// The access policy and the `suppress` list are checked before anything is
/// read.
pub(crate) fn fs_read_file(
    source: &dyn Source,
    access: Option<&AccessPolicy>,
    suppress: &Gitignore,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    ranges: Option<Vec<LineRange>>,
) -> ToolResult {
    let file = match source.locate(path) {
        Ok(file) => file,
        Err(message) => return error(message),
    };

    // `file.path` comes from the source's resolver, which is the form access
    // rules match on.
    let is_dir = file.kind == Kind::Directory;
    if let Err(message) = authorize_entry(access, Capability::Read, &file.path, is_dir) {
        return error(message);
    }
    // Matched on both forms: the resolved one so a symlink cannot dodge a
    // pattern naming its target, and the caller's own spelling so a pattern
    // naming the link closes that route too.
    if is_suppressed(suppress, &file.forms()) {
        return error(suppressed_note(file.path.as_str()));
    }

    let origin = source
        .origin()
        .map_or_default(|origin| format!(" at {origin}"));
    match file.kind {
        Kind::File => {}
        Kind::Missing => return error(format!("File not found{origin}.")),
        Kind::Directory | Kind::Other => return error(format!("Path is not a file{origin}.")),
    }

    let contents = source.read(&file)?;
    let ext = file.path.extension().unwrap_or_default();

    render(ext, &contents, start_line, end_line, ranges)
}

/// Format the requested line ranges of `contents` as a numbered code block
/// tagged with `ext`.
///
/// Accepts either `start_line`/`end_line` or `ranges`, not both.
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
