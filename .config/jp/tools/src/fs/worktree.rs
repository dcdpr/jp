//! The workspace's files as they are on disk.

use std::path::MAIN_SEPARATOR_STR;

use camino::{Utf8Path, Utf8PathBuf};
use ignore::{WalkBuilder, WalkState, gitignore::Gitignore};
use jp_tool::{AccessPolicy, EntryKind};

use super::{
    source::{Contents, Haystack, IgnoreRules, Kind, Located, Source, walk_filters},
    utils::{is_suppressed, resolve_workspace_path},
};
use crate::Error;

/// The working tree under a workspace root, including any external mount the
/// access policy approves.
pub(crate) struct Worktree<'a> {
    root: &'a Utf8Path,

    /// Decides which paths outside the workspace an approved mount reaches.
    access: Option<&'a AccessPolicy>,
}

impl<'a> Worktree<'a> {
    pub(crate) fn new(root: &'a Utf8Path, access: Option<&'a AccessPolicy>) -> Self {
        Self { root, access }
    }

    /// The partial-path filter selecting what `named` names from a walk.
    ///
    /// A directory gets a trailing separator, so `docs` matches entries under
    /// it without also matching a sibling `docs2`.
    /// Any other path keeps its shape, so `rfd/D` matches `rfd/D01.md`.
    fn filter(named: &Located) -> String {
        let mut filter = named.path.as_str().replace('/', MAIN_SEPARATOR_STR);
        if named.kind == Kind::Directory {
            filter.push_str(MAIN_SEPARATOR_STR);
        }
        filter
    }
}

impl Source for Worktree<'_> {
    fn root(&self) -> &Utf8Path {
        self.root
    }

    fn origin(&self) -> Option<String> {
        None
    }

    /// Symlinks are followed, so [`Located::path`] is the canonical
    /// workspace-relative path: a path reached through an in-workspace symlink
    /// is checked against the rule for its real location.
    /// A path through an approved mount has no canonical workspace-relative
    /// form and keeps its lexical one, which is what external rules match.
    fn locate(&self, path: &str) -> Result<Located, String> {
        let resolved = resolve_workspace_path(self.root, path, self.access)?;
        let kind = match resolved.kind {
            Some(EntryKind::File) => Kind::File,
            Some(EntryKind::Dir) => Kind::Directory,
            Some(EntryKind::Symlink | EntryKind::Other) => Kind::Other,
            None => Kind::Missing,
        };

        Ok(Located {
            path: resolved.relative,
            lexical: resolved.lexical,
            kind,
        })
    }

    fn files(
        &self,
        named: Option<&Located>,
        ignore: Option<&mut IgnoreRules>,
        suppress: &Gitignore,
    ) -> Vec<String> {
        let apply_ignore = ignore.is_some();
        let Some(named) = named else {
            return walk(
                &Walk {
                    root: self.root.to_owned(),
                    display_prefix: Utf8PathBuf::new(),
                    filter: None,
                    apply_ignore,
                },
                suppress,
            );
        };

        // A mount's files live outside the workspace, so the workspace's
        // `.ignore` rules say nothing about them: the walk applies the `.ignore`
        // files it finds in the mount, whatever `ignore` is.
        if let Some(rule) = self
            .access
            .and_then(|policy| policy.matching_fs_rule(&named.path))
            && rule.external()
            && let Some(target) = rule.approved_target()
        {
            return walk(
                &Walk {
                    root: target.to_owned(),
                    display_prefix: rule.lexical_path().to_owned(),
                    filter: Some(Self::filter(named)),
                    apply_ignore: true,
                },
                suppress,
            );
        }

        match named.kind {
            Kind::File => vec![named.path.as_str().replace('/', MAIN_SEPARATOR_STR)],

            // Walking the subtree as its own root is the only way to reach it:
            // the anchored root patterns do not prune reliably below the
            // workspace root, so scoping to it with a filter would find
            // nothing.
            Kind::Directory if !apply_ignore => walk(
                &Walk {
                    root: self.root.join(&named.path),
                    display_prefix: named.path.clone(),
                    filter: None,
                    apply_ignore: false,
                },
                suppress,
            ),

            // Scoped with a filter rather than by re-rooting: the walk starts
            // at the workspace root so the root `.ignore` applies consistently
            // (its anchored patterns like `docs/.vitepress/dist/` only prune
            // when the walk is rooted at the `.ignore` file).
            Kind::Directory | Kind::Other | Kind::Missing => walk(
                &Walk {
                    root: self.root.to_owned(),
                    display_prefix: Utf8PathBuf::new(),
                    filter: Some(Self::filter(named)),
                    apply_ignore,
                },
                suppress,
            ),
        }
    }

    /// Fails on a file that is not valid UTF-8.
    fn read(&self, file: &Located) -> Result<String, Error> {
        Ok(std::fs::read_to_string(self.root.join(&file.path))?)
    }

    fn haystacks(&self, files: Vec<String>) -> Result<Vec<Haystack>, Error> {
        Ok(files
            .into_iter()
            .map(|file| Haystack {
                contents: Contents::File(self.root.join(&file)),
                display: file,
            })
            .collect())
    }
}

/// Where to walk, and how to present what the walk finds.
struct Walk {
    /// Directory the walk is rooted at.
    root: Utf8PathBuf,

    /// Prefix prepended to each result so it is workspace-relative: empty for a
    /// walk from the workspace root, the directory for a walk of a subtree, and
    /// the mount name for an approved external mount.
    display_prefix: Utf8PathBuf,

    /// Partial path a result has to start with.
    filter: Option<String>,

    /// Whether `.ignore` files prune the walk.
    apply_ignore: bool,
}

/// Walk `spec` and return the regular files found, as display paths.
///
/// Each result is `display_prefix` joined with the entry's path relative to the
/// walk root.
/// Symlinks are not followed, which keeps a link nested inside an approved
/// mount from leading out of it.
fn walk(spec: &Walk, suppress: &Gitignore) -> Vec<String> {
    let walk_root = &spec.root;
    let (tx, matches) = crossbeam_channel::unbounded();
    let mut builder = WalkBuilder::new(walk_root);
    walk_filters(&mut builder, spec.apply_ignore);

    // The caller drops suppressed files from the result. Pruning them here
    // keeps the walk out of a suppressed tree, which can be far larger than
    // everything else.
    if !suppress.is_empty() {
        let suppress = suppress.clone();
        let walk_root = walk_root.to_owned();
        let display_prefix = spec.display_prefix.clone();
        builder.filter_entry(move |entry| {
            let Some(path) = Utf8Path::from_path(entry.path()) else {
                return true;
            };
            let Ok(relative) = path.strip_prefix(&walk_root) else {
                return true;
            };
            // Match the path as the caller sees it, so a pattern covering a mount
            // name reaches the mount's contents even though they live outside the
            // workspace on disk.
            let display = if display_prefix.as_str().is_empty() {
                relative.to_owned()
            } else {
                display_prefix.join(relative)
            };
            !is_suppressed(&suppress, &[&display])
        });
    }

    builder.build_parallel().run(|| {
        let tx = tx.clone();
        let filter = spec.filter.clone();
        let display_prefix = spec.display_prefix.clone();
        Box::new(move |entry| {
            // Ignore invalid entries.
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };

            // Ignore non-files.
            if entry.file_type().is_none_or(|ft| !ft.is_file()) {
                return WalkState::Continue;
            }

            let Ok(path) = Utf8PathBuf::try_from(entry.into_path()) else {
                return WalkState::Continue;
            };

            let Ok(relative) = path.strip_prefix(walk_root) else {
                return WalkState::Continue;
            };

            let display = if display_prefix.as_str().is_empty() {
                relative.to_owned()
            } else {
                display_prefix.join(relative)
            };

            if let Some(filter) = &filter
                && !display.as_str().starts_with(filter.as_str())
            {
                return WalkState::Continue;
            }

            let _result = tx.send(display.into_string());

            WalkState::Continue
        })
    });

    drop(tx);
    matches.into_iter().collect()
}
