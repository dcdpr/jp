//! Workspace comparisons between an earlier base state and the working tree.
//!
//! [`Compare`] is the single boundary between comparison backends and the rest
//! of the crate.
//! [`crate::snapshot`] records the returned changes as review versions without
//! depending on any version control system.
//! [`command::Commands`] is the command-based implementation: it runs the
//! commands under `plugins.command.review.options.comparisons` and parses git
//! or unified diff output (supported by git, jj, Mercurial, and `diff -u`).

pub(crate) mod command;
mod diff;

use std::{fs, io};

use camino::Utf8Path;

/// Source of file changes between an earlier base state and the working tree.
pub(crate) trait Compare {
    /// Return every file that differs between the base and the working tree in
    /// `root`, with each path listed at most once.
    ///
    /// Files inside the workspace-relative directory `excluded` are omitted
    /// without being read.
    fn changes(&self, root: &Utf8Path, excluded: Option<&Utf8Path>) -> Result<Vec<Change>, String>;
}

/// File that differs between the base state and the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// Working-tree path relative to the workspace root using `/` separators,
    /// or the base path for a deleted file.
    pub path: String,

    /// Path in the base state if the file was renamed.
    pub renamed_from: Option<String>,

    /// Content state in the base.
    pub before: Side,

    /// Content state in the working tree.
    pub after: Side,
}

/// Content state of a file on one side of a comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Side {
    /// File does not exist on this side.
    Absent,

    /// UTF-8 text content.
    Text(String),

    /// Non-UTF-8 (binary) content identified by hash.
    ///
    /// Uses the SHA-256 hash when read from disk, the diff-reported hash when
    /// parsed from diff output, or an empty string if neither is available.
    Binary(String),
}

/// Read the working-tree file at workspace-relative `path` under `root`.
///
/// Symbolic links return their link target path (matching git) without reading
/// the target file or directory.
/// Returns `Ok(None)` if `path` is missing, is a directory, or has a
/// non-directory parent component.
pub(crate) fn read_file(root: &Utf8Path, path: &str) -> Result<Option<Vec<u8>>, String> {
    let full = root.join(path);
    let failed = |error: io::Error| format!("{path}: {error}");
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(failed(error)),
    };
    if metadata.is_dir() {
        return Ok(None);
    }
    if metadata.is_symlink() {
        let target = fs::read_link(&full).map_err(failed)?;
        return Ok(Some(target.into_os_string().into_encoded_bytes()));
    }

    fs::read(&full).map(Some).map_err(failed)
}
