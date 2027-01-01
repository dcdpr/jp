//! Renames of a review's tracked files.
//!
//! A review names each file by its path, relative to the workspace root.
//! A [`Rename`] records that a tracked file moved to another path: from then on
//! the review tracks it under the new path, in every version.
//! [`current_name`] resolves a path a file once had, so a request that names
//! the old path still reaches the file.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::response::Role;

/// A recorded rename of a tracked file, as `review.json` stores it and the
/// detail of a review carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rename {
    /// The path the review tracked the file under before the rename.
    pub from: String,

    /// The path the review tracks the file under since.
    pub to: String,

    /// The version recorded by the rename: the first one recorded from the file
    /// at `to`.
    pub version: u32,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
}

/// What recording a rename answers, which is also what `jp -F json review
/// rename` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renamed {
    pub review: String,
    pub from: String,
    pub to: String,

    /// The version the rename recorded, which holds the file at `to`.
    pub version: u32,
}

/// Resolve `path` to the tracked file in `files` it names: `path` itself when
/// tracked, or the path that `renames`, in the order they were recorded, lead
/// to from it.
///
/// Returns `None` when `path` names no tracked file, now or before a rename.
#[must_use]
pub fn current_name<'a>(files: &'a [String], renames: &[Rename], path: &str) -> Option<&'a str> {
    let tracked = |name: &str| files.iter().find(|file| *file == name).map(String::as_str);
    if let Some(found) = tracked(path) {
        return Some(found);
    }

    let mut name = path;
    for rename in renames {
        if rename.from == name {
            name = &rename.to;
        }
    }

    tracked(name)
}

#[cfg(test)]
#[path = "rename_tests.rs"]
mod tests;
