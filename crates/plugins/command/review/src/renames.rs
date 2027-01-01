//! Renames of a review's tracked files.
//!
//! A review names each tracked file by its path, and a file that moves in the
//! working tree leaves its old path absent.
//! [`Review::rename`] records that a tracked file is at another path: it
//! replaces the old path with the new one everywhere the review stores a path,
//! in every version, and records the working tree as a new version.
//! The review then reads as if it had tracked the file under the new path from
//! the start, so anchors written before the rename still resolve, and a diff
//! across the rename compares the file with itself.
//!
//! Each rename is kept in `review.json`:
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
//! [`Review::current`] resolves a path a file had before a rename, and
//! [`Review::renamed_between`] lists the renames a pass or delegated review
//! message reports.
//!
//! A rename records a move already made and moves no file; [`crate::renaming`]
//! checks the working tree and snapshots it.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
pub use jp_review_api::Rename;
use jp_review_api::current_name;

use crate::{
    id::ReviewId,
    model::{Comment, Files, Refusal, Reply, Review, Role},
    paths,
};

/// Why a tracked file cannot be renamed as asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRefusal {
    /// The review tracks no file at this path; the paths it tracks follow.
    Untracked(String, Vec<String>),

    /// The review tracks a file at this path already, so no other file can be
    /// renamed to it.
    AlreadyTracked(String),

    /// The working tree still holds the tracked file at this path, so the file
    /// did not move.
    StillPresent(String),
}

impl RenameRefusal {
    /// The refusal as it reads to the user, about the review `id`.
    pub fn message(&self, id: ReviewId) -> String {
        match self {
            Self::Untracked(path, tracked) => format!(
                "`{path}` is not a file in {id}, which tracks {}.",
                tracked.join(", ")
            ),
            Self::AlreadyTracked(path) => format!("{id} tracks `{path}` already."),
            Self::StillPresent(path) => format!(
                "`{path}` is still in the working tree. A rename records a move already made: \
                 move the file first, or name the tracked file that moved."
            ),
        }
    }
}

impl From<RenameRefusal> for Refusal {
    fn from(why: RenameRefusal) -> Self {
        Self::Rename(why)
    }
}

/// A rename to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRename {
    /// The path the review tracks the file under.
    pub from: String,

    /// The path the file is at in the working tree.
    pub to: String,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
}

impl Review {
    /// Resolve `path` to the tracked file it names: `path` itself when tracked,
    /// or the path a file tracked as `path` before a rename has now.
    pub fn current(&self, path: &str) -> Option<&str> {
        current_name(&self.paths, &self.renames, path)
    }

    /// Resolve `typed`, a path relative to `cwd` or to `root`, to the tracked
    /// file it names ([`Review::current`]), checking `cwd` first.
    pub fn tracked(&self, root: &Utf8Path, cwd: &Utf8Path, typed: &str) -> Option<String> {
        paths::tracked(root, cwd, typed, |path| {
            self.current(path).map(ToOwned::to_owned)
        })
    }

    /// The tracked paths as they would be once `from` is renamed to `to`.
    ///
    /// Refused when the review is closed, tracks no file at `from`, or tracks
    /// one at `to` already.
    pub fn paths_renamed(&self, from: &str, to: &str) -> Result<Vec<String>, Refusal> {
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

    /// Rename the tracked file `new.from` to `new.to` in every path the review
    /// stores, and record `files` as the next version, returning its number.
    ///
    /// `files` holds the working tree at the paths [`Review::paths_renamed`]
    /// returns.
    /// The version is recorded even when `files` equals the latest version, so
    /// every version from it on was recorded after the rename.
    pub fn rename(&mut self, new: NewRename, files: Files) -> Result<u32, Refusal> {
        let (from, to) = (new.from.as_str(), new.to.as_str());
        self.paths = self.paths_renamed(from, to)?;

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

    /// The renames recorded after version `after` and up to version `until`:
    /// the ones a reader of version `after` doesn't know of when it reads
    /// version `until`.
    pub fn renamed_between(&self, after: u32, until: u32) -> impl Iterator<Item = &Rename> {
        self.renames
            .iter()
            .filter(move |rename| after < rename.version && rename.version <= until)
    }
}

impl Comment {
    /// Point every anchor the comment holds on the file `from` at the file
    /// `to`: its own, the ones its moves left, and those of its replies.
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
    /// Point the reply's change, reference, and suggestion anchors on the file
    /// `from` at the file `to`.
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
