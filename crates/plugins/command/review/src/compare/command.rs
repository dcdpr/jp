//! Command-based comparison backend running commands configured under
//! `plugins.command.review.options.comparisons`.
//!
//! [`Commands`] runs the `diff` command in the workspace root without a shell
//! and parses its output with [`super::diff`].
//! Because the diff includes full file context, one command yields the changed
//! file list, statuses, and both sides of each text file.
//! The working-tree side is verified against disk, retrying once on mismatch in
//! case a file changed while the diff ran.
//! The optional `new_files` command adds paths omitted from the diff, such as
//! untracked files.
//! Working-tree symbolic links are read as their target path rather than
//! dereferenced ([`super::read_file`]).

use std::{
    collections::BTreeMap,
    process::{Command, Output, Stdio},
};

use camino::{Utf8Component, Utf8Path};

use super::{
    Change, Compare, Side,
    diff::{self, Content, File, ParseError},
    read_file,
};
use crate::{options::Comparison, store};

/// Configured comparison commands with placeholder arguments substituted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Commands {
    /// Comparison name used in error messages.
    name: String,
    diff: Vec<String>,
    new_files: Option<Vec<String>>,
}

/// Reason a parsed diff entry could not be reconciled with the working tree.
enum DiffMatchError {
    /// File on disk differs from the diff output; retrying may succeed.
    Stale(String),

    /// Fatal error that retrying will not resolve.
    Failed(String),
}

impl Commands {
    /// Build commands for comparison `name`, substituting `{key}` placeholders
    /// from `args` or the comparison defaults.
    ///
    /// Returns an error if `args` contains an unknown argument or an invalid
    /// value (see [`Comparison::arguments`]).
    pub(crate) fn new(
        name: &str,
        comparison: &Comparison,
        args: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let values = comparison
            .arguments(args)
            .map_err(|error| format!("Comparison `{name}` cannot run: {error}."))?;
        let filled = |command: &Vec<String>| -> Vec<String> {
            command
                .iter()
                .map(|argument| {
                    values
                        .iter()
                        .fold(argument.clone(), |argument, (key, value)| {
                            argument.replace(&format!("{{{key}}}"), value)
                        })
                })
                .collect()
        };

        Ok(Self {
            name: name.to_owned(),
            diff: filled(&comparison.diff),
            new_files: comparison.new_files.as_ref().map(filled),
        })
    }

    /// Run the `diff` command in `root` and reconcile each entry outside
    /// `excluded` with disk.
    fn run_diff(
        &self,
        root: &Utf8Path,
        excluded: Option<&Utf8Path>,
    ) -> Result<Vec<Change>, DiffMatchError> {
        let output = self
            .run(root, "diff", &self.diff)
            .map_err(DiffMatchError::Failed)?;
        // `diff` exits with 1 when it finds differences.
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(DiffMatchError::Failed(
                self.format_command_error("diff", &self.diff, &output),
            ));
        }

        let files = diff::parse(&output.stdout)
            .map_err(|error| DiffMatchError::Failed(self.format_parse_error(error)))?;
        // Exit code 1 with empty diff output indicates a command error (for
        // example, `jj` on an unknown revision) rather than differences found.
        if files.is_empty() && !output.status.success() {
            return Err(DiffMatchError::Failed(
                self.format_command_error("diff", &self.diff, &output),
            ));
        }

        files
            .into_iter()
            .filter(|file| !is_excluded(&file.path, excluded))
            .map(|file| self.match_working_tree(root, file))
            .collect()
    }

    /// Reconcile parsed diff entry `file` with the working-tree file in `root`.
    fn match_working_tree(
        &self,
        root: &Utf8Path,
        mut file: File,
    ) -> Result<Change, DiffMatchError> {
        let path = normalize_relative_path(&file.path).map_err(DiffMatchError::Failed)?;
        let renamed_from = file
            .renamed_from
            .as_deref()
            .map(normalize_relative_path)
            .transpose()
            .map_err(DiffMatchError::Failed)?;
        if file.special {
            return Ok(Change {
                path,
                renamed_from,
                before: side_from_diff(file.before),
                after: side_from_diff(file.after),
            });
        }

        let disk_bytes = read_file(root, &path).map_err(DiffMatchError::Failed)?;
        let stale = || DiffMatchError::Stale(path.clone());
        let after = match (file.after, disk_bytes) {
            (Content::Absent, None) => Side::Absent,
            // Non-git unified diffs format an emptied file the same as a deleted one.
            (Content::Absent, Some(disk_bytes)) if disk_bytes.is_empty() => {
                Side::Text(String::new())
            }
            (Content::Absent, Some(_)) | (_, None) => return Err(stale()),
            (Content::Bytes(shown), Some(disk_bytes)) => {
                if !same_lines(&shown, &disk_bytes) {
                    return Err(self.classify_mismatch(&path, &shown, &disk_bytes));
                }
                if let Content::Bytes(before) = file.before {
                    file.before = Content::Bytes(match_line_endings(before, &shown, &disk_bytes));
                }
                side_from_bytes(disk_bytes)
            }
            (Content::Unchanged, Some(disk_bytes)) => side_from_bytes(disk_bytes),
            (Content::Binary(_), Some(disk_bytes)) => Side::Binary(store::hash_bytes(&disk_bytes)),
        };
        let before = match file.before {
            Content::Unchanged => after.clone(),
            other => side_from_diff(other),
        };

        Ok(Change {
            path,
            renamed_from,
            before,
            after,
        })
    }

    /// Distinguish a truncated diff from a stale working-tree file when
    /// `disk_bytes` differs from the diff output `shown`.
    fn classify_mismatch(&self, path: &str, shown: &[u8], disk_bytes: &[u8]) -> DiffMatchError {
        let printed_count = lines(shown).count();
        let is_truncated = lines(disk_bytes).count() > printed_count
            && lines(disk_bytes).take(printed_count).eq(lines(shown));
        if is_truncated {
            return DiffMatchError::Failed(
                self.format_parse_error(ParseError::Partial(path.to_owned())),
            );
        }

        DiffMatchError::Stale(path.to_owned())
    }

    /// Run `new_files` in `root` and return added [`Change`] entries for paths
    /// outside `excluded` that are not already present in `changes`.
    fn collect_new_files(
        &self,
        root: &Utf8Path,
        excluded: Option<&Utf8Path>,
        changes: &[Change],
    ) -> Result<Vec<Change>, String> {
        let Some(command) = &self.new_files else {
            return Ok(vec![]);
        };
        let output = self.run(root, "new_files", command)?;
        if !output.status.success() {
            return Err(self.format_command_error("new_files", command, &output));
        }

        let mut added = vec![];
        for line in output.stdout.split(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let path = normalize_relative_path(&self.parse_listed_path(line)?)?;
            if is_excluded(&path, excluded) || changes.iter().any(|change| change.path == path) {
                continue;
            }
            // Skip files removed between listing and reading.
            if let Some(disk_bytes) = read_file(root, &path)? {
                added.push(Change {
                    path,
                    renamed_from: None,
                    before: Side::Absent,
                    after: side_from_bytes(disk_bytes),
                });
            }
        }

        Ok(added)
    }

    /// Parse one path line from `new_files` output, unquoting C-escaped paths
    /// emitted by git.
    fn parse_listed_path(&self, line: &[u8]) -> Result<String, String> {
        let unreadable = || {
            format!(
                "The `new_files` command for comparison `{}` output an unreadable path: `{}`.",
                self.name,
                String::from_utf8_lossy(line)
            )
        };
        if line.starts_with(b"\"") {
            return diff::unquote_path(line)
                .map(|(path, _)| path)
                .map_err(|_| unreadable());
        }

        String::from_utf8(line.to_vec()).map_err(|_| unreadable())
    }

    /// Execute comparison command `option` in `root` without a shell.
    fn run(&self, root: &Utf8Path, option: &str, command: &[String]) -> Result<Output, String> {
        let (program, arguments) = command
            .split_first()
            .ok_or_else(|| format!("Comparison `{}` has no `{option}` command.", self.name))?;

        Command::new(program)
            .args(arguments)
            .current_dir(root)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                format!(
                    "Failed to run `{option}` command `{program}` for comparison `{}`: {error}",
                    self.name
                )
            })
    }

    /// Format an error message for a non-zero exit from `option`.
    fn format_command_error(&self, option: &str, command: &[String], output: &Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = match stderr.trim() {
            "" => String::new(),
            text => format!(": {text}"),
        };

        format!(
            "The `{option}` command `{}` for comparison `{}` failed ({}){stderr}",
            command.join(" "),
            self.name,
            output.status
        )
    }

    /// Format an error message for a diff parse failure.
    fn format_parse_error(&self, error: ParseError) -> String {
        match error {
            ParseError::Malformed(reason) => format!(
                "The `diff` command for comparison `{}` produced an unreadable diff: {reason}.",
                self.name
            ),
            ParseError::Partial(path) => format!(
                "The `diff` command for comparison `{}` produced a partial diff for `{path}`. It \
                 must include full file context: {}.",
                self.name,
                self.context_flag()
            ),
        }
    }

    /// Suggest the full-context flag for the configured `diff` program.
    fn context_flag(&self) -> &'static str {
        let program = self.diff.first().map_or_default(String::as_str);
        let program = Utf8Path::new(program).file_stem().unwrap_or(program);

        match program {
            "git" | "hg" => "pass `--unified=1000000`",
            "jj" => "pass `--context=1000000`",
            "diff" => "pass `-U 1000000`",
            _ => "increase the context line count",
        }
    }
}

impl Compare for Commands {
    fn changes(&self, root: &Utf8Path, excluded: Option<&Utf8Path>) -> Result<Vec<Change>, String> {
        let stale = |path: String| {
            format!(
                "The `diff` command for comparison `{}` did not match the working tree content of \
                 `{path}` on two consecutive attempts. This can happen if a clean/smudge filter \
                 rewrites the file on checkout or if the file is actively being modified.",
                self.name
            )
        };
        let mut changes = match self.run_diff(root, excluded) {
            Ok(changes) => changes,
            Err(DiffMatchError::Failed(error)) => return Err(error),
            Err(DiffMatchError::Stale(_)) => match self.run_diff(root, excluded) {
                Ok(changes) => changes,
                Err(DiffMatchError::Failed(error)) => return Err(error),
                Err(DiffMatchError::Stale(path)) => return Err(stale(path)),
            },
        };
        changes.extend(self.collect_new_files(root, excluded, &changes)?);
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        changes.dedup_by(|later, earlier| later.path == earlier.path);

        Ok(changes)
    }
}

/// Return `true` if the path `listed` by a comparison command is inside the
/// workspace-relative directory `excluded`.
///
/// A path that [`normalize_relative_path`] rejects is not excluded, so reading
/// it reports the error.
fn is_excluded(listed: &str, excluded: Option<&Utf8Path>) -> bool {
    let Some(excluded) = excluded else {
        return false;
    };

    normalize_relative_path(listed).is_ok_and(|path| Utf8Path::new(&path).starts_with(excluded))
}

/// Normalize `path` to a `/`-separated workspace-relative path.
///
/// Rejects absolute paths and parent-directory (`..`) components before the
/// path is read from the working tree.
fn normalize_relative_path(path: &str) -> Result<String, String> {
    let mut parts = vec![];
    for component in Utf8Path::new(path).components() {
        match component {
            Utf8Component::CurDir => {}
            Utf8Component::Normal(part) => parts.push(part),
            _ => {
                return Err(format!(
                    "Comparison path is outside the workspace: `{path}`"
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("Comparison path is not a file: `{path}`"));
    }

    Ok(parts.join("/"))
}

/// Classify raw file bytes as UTF-8 text or a SHA-256-hashed binary entry.
fn side_from_bytes(bytes: Vec<u8>) -> Side {
    match String::from_utf8(bytes) {
        Ok(text) => Side::Text(text),
        Err(error) => Side::Binary(store::hash_bytes(error.as_bytes())),
    }
}

/// Convert diff-parsed [`Content`] into a [`Side`] when no working-tree file is
/// read from disk.
fn side_from_diff(content: Content) -> Side {
    match content {
        Content::Absent => Side::Absent,
        Content::Bytes(bytes) => side_from_bytes(bytes),
        Content::Binary(id) => Side::Binary(id),
        Content::Unchanged => Side::Binary(String::new()),
    }
}

/// Yield each line of `bytes` without its trailing `\n` or `\r\n`, paired with
/// whether the line had a terminator.
fn lines(bytes: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let content = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"));

        (content.unwrap_or(line), content.is_some())
    })
}

/// Return `true` if `shown` and `disk_bytes` contain the same lines regardless
/// of LF vs CRLF endings (git can emit `\n` for CRLF working-tree files).
fn same_lines(shown: &[u8], disk_bytes: &[u8]) -> bool {
    shown == disk_bytes || lines(shown).eq(lines(disk_bytes))
}

/// Convert `before` (the base content from diff output) to match the line
/// endings of `disk_bytes` when `shown` differs from `disk_bytes` only in line
/// endings, preventing every line from appearing modified.
fn match_line_endings(before: Vec<u8>, shown: &[u8], disk_bytes: &[u8]) -> Vec<u8> {
    if shown == disk_bytes {
        return before;
    }

    let ending: &[u8] = if disk_bytes.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut out = Vec::with_capacity(before.len());
    for (line, ended) in lines(&before) {
        out.extend_from_slice(line);
        if ended {
            out.extend_from_slice(ending);
        }
    }

    out
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
