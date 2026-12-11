//! Where the read tools get the workspace's files from.
//!
//! `fs_list_files`, `fs_read_file`, and `fs_grep_files` decide which paths a
//! call may return: they check the access policy and the `suppress` list, scope
//! each prefix, and filter by extension.
//! A [`Source`] answers the questions those decisions rest on: what a path
//! names, which files exist, and what a file contains.
//!
//! [`Worktree`] answers from disk, and [`Revision`] from a git commit.
//!
//! [`Revision`]: super::revision::Revision
//! [`Worktree`]: super::worktree::Worktree

use camino::{Utf8Path, Utf8PathBuf};
use ignore::{IncrementalIgnore, WalkBuilder, gitignore::Gitignore};

use crate::Error;

/// A set of workspace files the read tools can list, read, and search.
pub(crate) trait Source {
    /// The workspace root, whose `.ignore` files decide what a listing omits.
    fn root(&self) -> &Utf8Path;

    /// What to call this source in a message about a path it does not hold,
    /// such as ``revision `HEAD~1` ``.
    ///
    /// `None` for the working tree, which a message does not need to name.
    fn origin(&self) -> Option<String>;

    /// Normalize a tool-call `path` and report what it names.
    ///
    /// # Errors
    ///
    /// Returns the message for a path that is empty, absolute, or outside the
    /// workspace.
    fn locate(&self, path: &str) -> Result<Located, String>;

    /// The regular files `named` selects, as workspace-relative paths, or every
    /// file when `named` is `None`.
    ///
    /// A file selects itself, a directory selects the files under it, and any
    /// other path selects the files whose path starts with it.
    ///
    /// With `ignore` set, files the workspace's `.ignore` rules exclude are
    /// omitted.
    ///
    /// `suppress` matches paths the caller drops from the result anyway, so an
    /// implementation may skip them instead of enumerating them.
    fn files(
        &self,
        named: Option<&Located>,
        ignore: Option<&mut IgnoreRules>,
        suppress: &Gitignore,
    ) -> Vec<String>;

    /// The contents of `file`, which names a file.
    ///
    /// # Errors
    ///
    /// Returns an error when the contents cannot be read.
    fn read(&self, file: &Located) -> Result<String, Error>;

    /// Pair each of `files`, as [`files`] returned them, with its contents to
    /// search.
    ///
    /// # Errors
    ///
    /// Returns an error when the contents cannot be read.
    ///
    /// [`files`]: Self::files
    fn haystacks(&self, files: Vec<String>) -> Result<Vec<Haystack>, Error>;
}

/// A tool-call path, normalized, and what it names in a [`Source`].
#[derive(Debug)]
pub(crate) struct Located {
    /// The path access rules match on, and the one reported back.
    pub(crate) path: Utf8PathBuf,

    /// The path as the caller wrote it, normalized lexically.
    ///
    /// Differs from `path` when the caller's path passes through a symlink.
    pub(crate) lexical: Utf8PathBuf,

    /// What sits at the path.
    pub(crate) kind: Kind,
}

impl Located {
    /// The forms of the path a `suppress` pattern is matched against, so a
    /// pattern applies whether it names the real location or the symlink the
    /// caller came through.
    pub(crate) fn forms(&self) -> [&Utf8Path; 2] {
        [&self.path, &self.lexical]
    }
}

/// What a [`Located`] path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A regular file.
    File,

    /// A directory.
    Directory,

    /// Something that is neither, such as a socket.
    Other,

    /// Nothing.
    Missing,
}

/// A file to search, and the path its matches are reported under.
pub(crate) struct Haystack {
    pub(crate) display: String,
    pub(crate) contents: Contents,
}

/// Where the bytes of a [`Haystack`] are.
pub(crate) enum Contents {
    /// In a file on disk, which the searcher reads.
    File(Utf8PathBuf),

    /// In memory.
    Text(String),
}

/// Apply the path-filtering configuration shared by the working-tree walk and
/// [`IgnoreRules`].
///
/// Both are configured from here so the matcher's verdict is the walk's
/// behavior: configuring them separately would let a path be reported reachable
/// and then pruned anyway, or the reverse.
pub(super) fn walk_filters(builder: &mut WalkBuilder, apply_ignore: bool) -> &mut WalkBuilder {
    builder
        // Include hidden and otherwise ignored files.
        .standard_filters(false)
        .follow_links(false)
        // Respect `.ignore` files (also in parent directories).
        .ignore(apply_ignore)
        .parents(apply_ignore)
}

/// The ignore rules the working-tree walk applies, queryable one path at a
/// time.
///
/// Answers what the walk would do with a path without walking to it.
/// Rules from `.ignore` files in subdirectories count, not just the root one:
/// the matcher loads each queried path's directory chain on demand.
pub(crate) struct IgnoreRules(Option<IncrementalIgnore>);

impl IgnoreRules {
    pub(crate) fn for_workspace(root: &Utf8Path) -> Self {
        let mut builder = WalkBuilder::new(root);
        walk_filters(&mut builder, true);
        Self(builder.build_matchers().into_iter().next())
    }

    /// Whether the walk prunes `relative`, which must be workspace-relative and
    /// free of `..` components.
    ///
    /// A path under a pruned directory is pruned too.
    ///
    /// Reports nothing as pruned when the matcher could not be built, so a
    /// matcher failure surfaces files rather than hiding them.
    pub(crate) fn prunes(&mut self, relative: &Utf8Path, is_dir: bool) -> bool {
        self.0
            .as_mut()
            .is_some_and(|rules| rules.matched(relative, is_dir).is_ignore())
    }
}
