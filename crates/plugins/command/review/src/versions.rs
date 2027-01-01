//! File lookups per version and rename tracking across versions.
//!
//! A named-file review lists the same paths in every version.
//! A comparison review records two kinds of versions: working-tree versions
//! (listing files that differed from the base at snapshot time) and base
//! versions (storing the base state of those files).
//! Each working-tree version references its base via [`Version::base`]; any
//! file omitted from a working-tree version but present in its base version
//! inherits the base content ([`VersionFiles::entry`]).
//!
//! Renames are tracked so comments follow moved files across versions.
//! Between two versions, entries match when their paths match or their base
//! paths match.
//! Files absent from the base are followed across a rename only when their
//! content is unchanged ([`VersionFiles::resolve_path_in`]).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};

use crate::model::{FileContent, FileEntry, Files, Review, Version};

/// Files of one version paired with the base version it compares against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VersionFiles<'a> {
    pub files: &'a Files,
    pub base: Option<&'a Files>,
}

impl<'a> VersionFiles<'a> {
    /// Return the entry for `path` in this version, falling back to the base
    /// version for files omitted because they matched the base.
    ///
    /// Returns `None` if `path` was renamed to another path in this version.
    pub(crate) fn entry(&self, path: &str) -> Option<&'a FileEntry> {
        if let Some(entry) = self.files.get(path) {
            return Some(entry);
        }

        let entry = self.base?.get(path)?;

        (!self.is_rename_source(path)).then_some(entry)
    }

    /// Return `true` if any entry in this version was renamed from `path`.
    fn is_rename_source(&self, path: &str) -> bool {
        self.files
            .values()
            .any(|own| own.from.as_deref() == Some(path))
    }

    /// Return the path of `path` in the base version: its `from` path if
    /// renamed, or `path` itself if the file exists in the base.
    ///
    /// Returns `None` if the version has no base or the file does not exist in
    /// the base.
    /// A new file at a path that another file was renamed from has no base
    /// entry; the base entry at that path belongs to the renamed file.
    pub(crate) fn base_path(&self, path: &str) -> Option<&'a str> {
        let base = self.base?;
        if let Some(from) = self.files.get(path).and_then(|entry| entry.from.as_deref()) {
            return Some(from);
        }
        if self.is_rename_source(path) {
            return None;
        }

        self.entry(path)?;
        base.get_key_value(path)
            .filter(|(_, entry)| entry.exists())
            .map(|(path, _)| path.as_str())
    }

    /// Return the path in this version corresponding to `base_path` in the base
    /// version.
    pub(crate) fn at_base_path(&self, base_path: &str) -> Option<&'a str> {
        let renamed = self
            .files
            .iter()
            .find(|(_, entry)| entry.from.as_deref() == Some(base_path))
            .map(|(path, _)| path.as_str());
        let same = || {
            self.base_path(base_path)
                .filter(|found| *found == base_path)
        };

        renamed.or_else(same)
    }

    /// Resolve the path in `next` for the file at `path` in this version, or
    /// `None` if `next` does not contain the file.
    ///
    /// Matches by identical path first, then by shared base path.
    /// For files absent from the base, falls back to matching a unique added
    /// file in `next` with identical content
    /// ([`VersionFiles::match_unique_added_move`]).
    pub(crate) fn resolve_path_in(&self, path: &str, next: &VersionFiles<'_>) -> Option<String> {
        let next_entry = next.entry(path);
        if next_entry.is_some_and(FileEntry::exists) {
            return Some(path.to_owned());
        }
        if let Some(base_path) = self.base_path(path) {
            return next
                .at_base_path(base_path)
                .or(next_entry.map(|_| path))
                .map(ToOwned::to_owned);
        }

        let own = self.files.get(path).filter(|entry| entry.exists());
        let moved = own.and_then(|own| self.match_unique_added_move(&own.content, next));

        moved.or_else(|| next_entry.map(|_| path.to_owned()))
    }

    /// Find the unique path in `next` that an added file with `content` moved
    /// to.
    ///
    /// Returns `None` unless exactly one file with `content` disappeared from
    /// this version and exactly one appeared in `next`; otherwise content alone
    /// is ambiguous.
    fn match_unique_added_move(
        &self,
        content: &FileContent,
        next: &VersionFiles<'_>,
    ) -> Option<String> {
        let mut joined = next.unmatched_added_files(content, self);
        let target = joined.next()?;
        let unique =
            joined.next().is_none() && self.unmatched_added_files(content, next).count() == 1;

        unique.then(|| target.to_owned())
    }

    /// Yield paths in this version that match `content`, have no base entry,
    /// and do not exist at the same path in `other`.
    fn unmatched_added_files(
        &self,
        content: &FileContent,
        other: &VersionFiles<'_>,
    ) -> impl Iterator<Item = &'a str> {
        self.files
            .iter()
            .filter(move |(_, entry)| entry.content == *content)
            .filter(|(path, _)| self.base_path(path).is_none())
            .filter(|(path, _)| !other.entry(path).is_some_and(FileEntry::exists))
            .map(|(path, _)| path.as_str())
    }
}

impl Review {
    /// Record `files` as the next version comparing against `base`, returning
    /// its version number.
    pub fn record_with_base(&mut self, files: Files, base: u32, at: DateTime<Utc>) -> u32 {
        let number = self.record(files, None, at);
        if let Some(version) = self.versions.last_mut() {
            version.base = Some(base);
        }

        number
    }

    /// Return `true` if version `number` is referenced as the base of another
    /// version.
    pub fn is_base(&self, number: u32) -> bool {
        self.versions
            .iter()
            .any(|version| version.base == Some(number))
    }

    /// Return a [`VersionFiles`] view of version `number` paired with its base
    /// version.
    pub(crate) fn version_files(&self, number: u32) -> Option<VersionFiles<'_>> {
        let version = self.version(number)?;
        let base = version.base.and_then(|base| self.version(base));

        Some(VersionFiles {
            files: &version.files,
            base: base.map(|base| &base.files),
        })
    }

    /// Return the file paths listed in version `number`, with named review
    /// paths first in declaration order followed by remaining paths in sorted
    /// order.
    pub fn files(&self, number: u32) -> Vec<&str> {
        let Some(version) = self.version(number) else {
            return vec![];
        };
        let named = self
            .paths
            .iter()
            .filter(|path| version.files.contains_key(*path));
        let others = version
            .files
            .keys()
            .filter(|path| !self.paths.contains(path));

        named.chain(others).map(String::as_str).collect()
    }

    /// Return the file paths listed in the latest version.
    pub fn latest_files(&self) -> Vec<&str> {
        self.latest()
            .map_or_default(|latest| self.files(latest.number))
    }

    /// Return all unique file paths listed in any version of the review,
    /// sorted.
    pub fn known_files(&self) -> Vec<&str> {
        let known: BTreeSet<&str> = self
            .versions
            .iter()
            .flat_map(|version| version.files.keys())
            .map(String::as_str)
            .collect();

        known.into_iter().collect()
    }

    /// Return the [`FileEntry`] for `path` in version `number`, falling back to
    /// the base version if the file was omitted because it matched the base.
    pub fn entry(&self, number: u32, path: &str) -> Option<&FileEntry> {
        self.version_files(number)?.entry(path)
    }

    /// Return the blob hash for `path` in version `number`, or `None` if the
    /// version does not exist, the file is absent, or the file is binary.
    pub fn blob(&self, number: u32, path: &str) -> Option<&str> {
        self.entry(number, path)?.blob()
    }

    /// Resolve the path in version `to` for the file at `path` in version
    /// `from`, following renames.
    ///
    /// Returns `None` if version `to` does not contain the file.
    /// Maps between working-tree paths and base paths when crossing between a
    /// working-tree version and a base version.
    pub fn path_in(&self, from: u32, path: &str, to: u32) -> Option<String> {
        match (self.is_base(from), self.is_base(to)) {
            _ if from == to => self.entry(to, path).map(|_| path.to_owned()),
            (false, false) => self.follow_working_tree_path(from, path, to),
            (true, true) => self.entry(to, path).map(|_| path.to_owned()),
            (false, true) => {
                let near = self.nearest_version_for_base(to, from)?;
                let resolved = self.follow_working_tree_path(from, path, near)?;
                self.version_files(near)?
                    .base_path(&resolved)
                    .map(ToOwned::to_owned)
            }
            (true, false) => {
                let base = self.version(to)?.base?;
                let key = self.path_in(from, path, base)?;
                self.version_files(to)?
                    .at_base_path(&key)
                    .map(ToOwned::to_owned)
            }
        }
    }

    /// Trace `path` step-by-step across working-tree versions between `from`
    /// and `to`.
    ///
    /// Intermediate versions that omit the file leave the path unchanged.
    fn follow_working_tree_path(&self, from: u32, path: &str, to: u32) -> Option<String> {
        let (low, high) = (from.min(to), from.max(to));
        let mut steps: Vec<&Version> = self
            .versions
            .iter()
            .filter(|version| (low..=high).contains(&version.number))
            .filter(|version| !self.is_base(version.number))
            .collect();
        if from > to {
            steps.reverse();
        }

        let mut path = path.to_owned();
        for pair in steps.windows(2) {
            let (here, next) = (
                self.version_files(pair[0].number)?,
                self.version_files(pair[1].number)?,
            );
            if let Some(resolved) = here.resolve_path_in(&path, &next) {
                path = resolved;
            }
        }
        self.entry(to, &path)?;

        Some(path)
    }

    /// Return the working-tree version comparing against `base` whose number is
    /// closest to `number`.
    fn nearest_version_for_base(&self, base: u32, number: u32) -> Option<u32> {
        self.versions
            .iter()
            .filter(|version| version.base == Some(base))
            .map(|version| version.number)
            .min_by_key(|found| found.abs_diff(number))
    }

    /// Pair each file listed in version `from` or version `to` as
    /// `(path_in_from, path_in_to)`, following renames.
    ///
    /// Files from `to` appear first in the order returned by [`Review::files`].
    pub fn file_pairs(&self, from: u32, to: u32) -> Vec<(Option<String>, Option<String>)> {
        let mut pairs: Vec<(Option<String>, Option<String>)> = vec![];
        for path in self.files(to) {
            pairs.push((self.path_in(to, path, from), Some(path.to_owned())));
        }
        for path in self.files(from) {
            if pairs.iter().any(|(old, _)| old.as_deref() == Some(path)) {
                continue;
            }
            let new = self.path_in(from, path, to);
            if new.is_none() || !pairs.iter().any(|(_, found)| *found == new) {
                pairs.push((Some(path.to_owned()), new));
            }
        }

        pairs
    }
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
