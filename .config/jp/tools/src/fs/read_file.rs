use camino::Utf8Path;
use ignore::gitignore::Gitignore;
use jp_tool::{AccessPolicy, Capability, Context};

use super::{
    revision::{Revision, git_path},
    utils::{authorize, authorize_entry, is_suppressed, resolve_workspace_path, suppressed_note},
};
use crate::util::{ToolResult, error};

pub(crate) async fn fs_read_file(
    ctx: &Context,
    suppress: &Gitignore,
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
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

    render(ext, &contents, start_line, end_line)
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

    render(ext, &contents, start_line, end_line)
}

/// Number each line of `contents` within the requested range, in a code block
/// tagged `ext`.
fn render(
    ext: &str,
    contents: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> ToolResult {
    let lines = contents.split('\n').count();

    if start_line.is_some_and(|v| v > end_line.unwrap_or(usize::MAX)) {
        return error("`start_line` must be less than or equal to `end_line`.");
    } else if start_line.is_some_and(|v| v == 0) {
        return error("`start_line` must be greater than 0.");
    } else if end_line.is_some_and(|v| v == 0) {
        return error("`end_line` must be greater than 0.");
    } else if start_line.is_some_and(|v| v > contents.lines().count()) {
        return error(format!(
            "`start_line` is greater than the number of lines in the file ({lines})."
        ));
    }

    let start = start_line.unwrap_or(1);
    let end = end_line.unwrap_or(lines).min(lines);
    let width = end.to_string().len();

    // Number every line with its absolute position so the model can feed a
    // range straight back to this tool (or to the line-addressed git tools).
    let mut body = contents
        .split('\n')
        .enumerate()
        .filter(|(idx, _)| {
            let num = idx + 1;
            num >= start && num <= end
        })
        .map(|(idx, line)| format!("{num:>width$}: {line}", num = idx + 1))
        .collect::<Vec<_>>()
        .join("\n");

    if end < lines {
        body.push_str(&format!("\n... (truncated after line #{end}) ..."));
    }

    Ok(indoc::formatdoc! {"
        ```{ext}
        {body}
        ```
    "}
    .into())
}

#[cfg(test)]
#[path = "read_file_tests.rs"]
mod tests;
