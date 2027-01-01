//! Tracked-file renames in the review model.
//!
//! A review identifies each tracked file by its workspace-relative path, so
//! moving a file in the working tree leaves its old path absent.
//! [`Review::rename`] records that a tracked file moved to a new path: it
//! rewrites the old path to the new path across all stored versions, anchors,
//! approvals, and read progress, then records the working tree as a new
//! version.
//! Anchors created before the rename keep resolving, and diffs across the
//! rename compare the file against its earlier versions.
//!
//! Each rename is stored in `review.json`:
//!
//! ```json
//! "renames": [{
//!   "from": "docs/old.md",
//!   "to": "docs/new.md",
//!   "version": 5,
//!   "role": "assistant",
//!   "author": "jp",
//!   "created_at": "2026-11-17T10:04:00Z"
//! }]
//! ```
//!
//! [`Review::resolve_path`] resolves former paths to their current tracked
//! path, and [`Review::renamed_between`] lists renames to report in pass and
//! delegated review messages.
//!
//! This module defines the data model and state transitions;
//! [`crate::renaming`] validates the working tree and snapshots it.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
pub use jp_review_api::Rename;
use jp_review_api::resolve_path;

use crate::{
    id::ReviewId,
    model::{Comment, Files, Refusal, Reply, Review, Role},
    paths,
};

/// Reason a tracked file cannot be renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRefusal {
    /// The review does not track the given source path; the second field lists
    /// tracked paths.
    Untracked(String, Vec<String>),

    /// The review already tracks a file at the given destination path.
    AlreadyTracked(String),

    /// A file still exists at the source path in the working tree.
    StillPresent(String),
}

impl RenameRefusal {
    /// Format the user-facing refusal message for review `id`.
    pub fn message(&self, id: ReviewId) -> String {
        match self {
            Self::Untracked(path, tracked) => format!(
                "`{path}` is not a file in {id}, which tracks {}.",
                tracked.join(", ")
            ),
            Self::AlreadyTracked(path) => format!("{id} already tracks `{path}`."),
            Self::StillPresent(path) => format!(
                "`{path}` still exists in the working tree. Recording a rename does not move \
                 files. Move the file first, or pass the tracked path that moved."
            ),
        }
    }
}

impl From<RenameRefusal> for Refusal {
    fn from(why: RenameRefusal) -> Self {
        Self::Rename(why)
    }
}

/// Input for recording a tracked-file rename on a [`Review`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRename {
    /// Currently tracked path of the file.
    pub from: String,

    /// New workspace-relative path of the file.
    pub to: String,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
}

impl Review {
    /// Resolve `path` to its current tracked path, following any recorded
    /// renames.
    pub fn resolve_path(&self, path: &str) -> Option<&str> {
        resolve_path(&self.paths, &self.renames, path)
    }

    /// Resolve `typed` (relative to `cwd` first, then `root`) to a tracked file
    /// in the review: either the current path of a named file (following
    /// recorded renames) or an exact entry in `files`.
    ///
    /// Comparison reviews have no static `paths`, so they resolve solely
    /// against `files`.
    pub fn resolve_tracked_path(
        &self,
        root: &Utf8Path,
        cwd: &Utf8Path,
        files: &[String],
        typed: &str,
    ) -> Option<String> {
        paths::tracked(root, cwd, typed, |path| {
            self.resolve_path(path)
                .map(ToOwned::to_owned)
                .or_else(|| files.iter().find(|file| *file == path).cloned())
        })
    }

    /// Return the tracked paths with `from` replaced by `to`.
    ///
    /// Returns an error if the review is closed, does not track `from`, or
    /// already tracks `to`.
    pub fn paths_after_rename(&self, from: &str, to: &str) -> Result<Vec<String>, Refusal> {
        self.writable()?;
        if !self.paths.iter().any(|path| path == from) {
            let tracked = self.paths.clone();
            return Err(RenameRefusal::Untracked(from.to_owned(), tracked).into());
        }
        if self.paths.iter().any(|path| path == to) {
            return Err(RenameRefusal::AlreadyTracked(to.to_owned()).into());
        }

        Ok(self
            .paths
            .iter()
            .map(|path| if path == from { to } else { path })
            .map(ToOwned::to_owned)
            .collect())
    }

    /// Replace `new.from` with `new.to` in all stored paths and record `files`
    /// as the next version, returning its version number.
    ///
    /// `files` must reflect the working tree at the paths returned by
    /// [`Review::paths_after_rename`].
    /// A new version is always recorded even if file contents are unchanged,
    /// marking the version at which the rename took effect.
    pub fn rename(&mut self, new: NewRename, files: Files) -> Result<u32, Refusal> {
        let (from, to) = (new.from.as_str(), new.to.as_str());
        self.paths = self.paths_after_rename(from, to)?;

        for version in &mut self.versions {
            if let Some(blob) = version.files.remove(from) {
                version.files.insert(to.to_owned(), blob);
            }
        }
        for comment in &mut self.comments {
            comment.rename(from, to);
        }
        for approval in &mut self.progress.approvals {
            approval.anchor.rename(from, to);
        }
        if let Some(read) = self.progress.read_until.remove(from) {
            self.progress.read_until.insert(to.to_owned(), read);
        }

        let version = self.record(files, None, new.created_at);
        self.renames.push(Rename {
            from: new.from,
            to: new.to,
            version,
            role: new.role,
            author: new.author,
            created_at: new.created_at,
        });

        Ok(version)
    }

    /// Return renames recorded after version `after` through version `until`.
    pub fn renamed_between(&self, after: u32, until: u32) -> impl Iterator<Item = &Rename> {
        self.renames
            .iter()
            .filter(move |rename| after < rename.version && rename.version <= until)
    }
}

impl Comment {
    /// Update all anchors on `from` (the comment's own anchor, move history,
    /// and replies) to `to`.
    fn rename(&mut self, from: &str, to: &str) {
        self.content.anchor.rename(from, to);
        for moved in &mut self.moves {
            moved.from.rename(from, to);
        }
        for reply in self.replies.iter_mut().chain(&mut self.draft_reply) {
            reply.rename(from, to);
        }
    }
}

impl Reply {
    /// Update change, reference, and suggestion anchors on `from` to `to`.
    fn rename(&mut self, from: &str, to: &str) {
        let suggested = self.suggestion.as_mut().map(|made| &mut made.anchor);
        let anchors = self
            .change
            .iter_mut()
            .chain(&mut self.reference)
            .chain(suggested);
        for anchor in anchors {
            anchor.rename(from, to);
        }
    }
}

#[cfg(test)]
#[path = "renames_tests.rs"]
mod tests;
