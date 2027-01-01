//! Comparisons: the files that differ between an earlier workspace state and
//! the working tree, with what each held before and holds now.
//!
//! [`Compare`] is the one interface the rest of the crate asks for a
//! difference.
//! `snapshot` records what it answers as versions, and nothing outside this
//! module knows where the answer comes from.
//! [`command::Commands`] is the only source: it runs the commands of a
//! configured comparison (`plugins.command.review.options.comparisons`) and
//! reads the diff they print, which git, jj, and Mercurial can all write in
//! git's format.
//! A source that asks a version control system directly would be a second
//! implementation of [`Compare`].

pub(crate) mod command;
mod diff;

use camino::Utf8Path;

/// A source of the difference between an earlier workspace state, the base, and
/// the working tree.
pub(crate) trait Compare {
    /// Every file that differs between the base and the working tree in `root`,
    /// each path once.
    fn changes(&self, root: &Utf8Path) -> Result<Vec<Change>, String>;
}

/// A file that differs between the base and the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// The file's path in the working tree, relative to the workspace root and
    /// separated by `/`; for a deleted file, the path it had in the base.
    pub path: String,

    /// The path the file has in the base, when it was renamed since.
    pub renamed_from: Option<String>,

    /// What the base holds of the file.
    pub before: Side,

    /// What the working tree holds of the file.
    pub after: Side,
}

/// What one side of a comparison holds of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Side {
    /// No file.
    Absent,

    /// UTF-8 text.
    Text(String),

    /// Content that is not UTF-8 text, as a hash identifying it: its SHA-256
    /// when the content was read, and otherwise what the source identifies it
    /// by, which is empty when it identifies none.
    Binary(String),
}
