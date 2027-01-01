//! Tracked-file rename records and path resolution.
//!
//! A review identifies each tracked file by its workspace-relative path.
//! [`Rename`] records a move from one path to another, after which the review
//! tracks the file under the new path across all versions.
//! [`resolve_path`] resolves former file paths so requests referencing an old
//! path still reach the file.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::response::Role;

/// A recorded rename of a tracked file, stored in `review.json` and returned in
/// review detail responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rename {
    /// Tracked path before the rename.
    pub from: String,

    /// Tracked path after the rename.
    pub to: String,

    /// Version recorded by the rename, capturing the file at `to`.
    pub version: u32,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
}

/// Response from recording a file rename (`POST /api/reviews/{id}/renames` and
/// `jp -F json review rename`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renamed {
    pub review: String,
    pub from: String,
    pub to: String,

    /// Version recorded by the rename, capturing the file at `to`.
    pub version: u32,
}

/// Resolve `path` to its current tracked path in `files`.
///
/// Returns `path` directly if it is currently tracked, or follows recorded
/// `renames` in chronological order to find the current path.
/// Returns `None` if `path` does not match any current or former tracked file.
#[must_use]
pub fn resolve_path<'a>(files: &'a [String], renames: &[Rename], path: &str) -> Option<&'a str> {
    let tracked = |candidate: &str| {
        files
            .iter()
            .find(|file| *file == candidate)
            .map(String::as_str)
    };
    if let Some(found) = tracked(path) {
        return Some(found);
    }

    let mut current = path;
    for rename in renames {
        if rename.from == current {
            current = &rename.to;
        }
    }

    tracked(current)
}

#[cfg(test)]
#[path = "rename_tests.rs"]
mod tests;
