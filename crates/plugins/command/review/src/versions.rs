//! Which files each version of a review holds, and how one file is followed
//! from a version to another.
//!
//! A review of named files lists the same paths in every version.
//! A review of a comparison records two kinds of versions: those of the working
//! tree, each listing the files that differed from the base when it was
//! recorded, and base versions, holding what those files are compared with.
//! Each working-tree version names the base version it compares against
//! ([`Version::base`]), and a file it leaves out that its base lists held the
//! base's content ([`Held::entry`]).
//!
//! A file keeps its comments when it is renamed.
//! Between two versions, two entries are the same file when their paths match
//! or their paths in the base match; a file the base doesn't hold is followed
//! to a new path only when its content is unchanged ([`Held::carried`]).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};

use crate::model::{FileEntry, Files, Review, Version};

/// The files of one version, with those of the base version it compares
/// against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held<'a> {
    pub files: &'a Files,
    pub base: Option<&'a Files>,
}

impl<'a> Held<'a> {
    /// What the version holds of `path`: its own entry, or the base's for a
    /// file the version leaves out because it didn't differ from the base.
    ///
    /// A path one of the version's files was renamed from is that file, not one
    /// left out.
    pub(crate) fn entry(&self, path: &str) -> Option<&'a FileEntry> {
        if let Some(entry) = self.files.get(path) {
            return Some(entry);
        }

        let entry = self.base?.get(path)?;
        let renamed = self
            .files
            .values()
            .any(|own| own.from.as_deref() == Some(path));

        (!renamed).then_some(entry)
    }

    /// The path the file at `path` has in the base: the one it was renamed
    /// from, or its own when the base holds a file there.
    ///
    /// `None` for a file the base doesn't hold, and in a version with no base.
    pub(crate) fn base_path(&self, path: &str) -> Option<&'a str> {
        let base = self.base?;
        if let Some(from) = self.files.get(path).and_then(|entry| entry.from.as_deref()) {
            return Some(from);
        }

        self.entry(path)?;
        base.get_key_value(path)
            .filter(|(_, entry)| entry.exists())
            .map(|(path, _)| path.as_str())
    }

    /// The path in this version of the file the base holds at `base_path`.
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

    /// The path in `next` of the file this version holds at `path`; `None` when
    /// `next` holds no such file.
    ///
    /// The same path when `next` holds a file there, then the path of the file
    /// with the same path in the base.
    /// A file the base doesn't hold is followed to a path this version holds no
    /// file at only when its content is the same there.
    pub(crate) fn carried(&self, path: &str, next: &Held<'_>) -> Option<String> {
        let there = next.entry(path);
        if there.is_some_and(FileEntry::exists) {
            return Some(path.to_owned());
        }
        if let Some(base_path) = self.base_path(path) {
            return next
                .at_base_path(base_path)
                .or(there.map(|_| path))
                .map(ToOwned::to_owned);
        }

        let own = self.files.get(path).filter(|entry| entry.exists());
        let moved = own.and_then(|own| {
            next.files
                .iter()
                .filter(|(other, _)| !self.entry(other).is_some_and(FileEntry::exists))
                .filter(|(other, _)| next.base_path(other).is_none())
                .find(|(_, entry)| entry.content == own.content)
                .map(|(other, _)| other.clone())
        });

        moved.or_else(|| there.map(|_| path.to_owned()))
    }
}

impl Review {
    /// Record `files` as the next version, which compares against the base
    /// version `base`, returning its number.
    pub fn record_against(&mut self, files: Files, base: u32, at: DateTime<Utc>) -> u32 {
        let number = self.record(files, None, at);
        if let Some(version) = self.versions.last_mut() {
            version.base = Some(base);
        }

        number
    }

    /// Whether version `number` holds the base side of a comparison: another
    /// version compares against it.
    pub fn is_base(&self, number: u32) -> bool {
        self.versions
            .iter()
            .any(|version| version.base == Some(number))
    }

    /// The files of version `number`, with those of the base it compares
    /// against.
    pub(crate) fn held(&self, number: u32) -> Option<Held<'_>> {
        let version = self.version(number)?;
        let base = version.base.and_then(|base| self.version(base));

        Some(Held {
            files: &version.files,
            base: base.map(|base| &base.files),
        })
    }

    /// The paths version `number` lists: those the review was started with in
    /// the order they were given, then the others by name.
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

    /// The paths the latest version lists.
    pub fn latest_files(&self) -> Vec<&str> {
        self.latest()
            .map_or_default(|latest| self.files(latest.number))
    }

    /// Every path a version of the review lists, by name.
    pub fn known_files(&self) -> Vec<&str> {
        let known: BTreeSet<&str> = self
            .versions
            .iter()
            .flat_map(|version| version.files.keys())
            .map(String::as_str)
            .collect();

        known.into_iter().collect()
    }

    /// What version `number` holds of `path`; `None` when there is no such
    /// version, or it doesn't know the file.
    ///
    /// A file the version leaves out because it didn't differ from its base is
    /// read from the base version.
    pub fn entry(&self, number: u32, path: &str) -> Option<&FileEntry> {
        self.held(number)?.entry(path)
    }

    /// The blob holding the text of `path` in version `number`; `None` when
    /// there is no such version, or the file was absent from it or not text.
    pub fn blob(&self, number: u32, path: &str) -> Option<&str> {
        self.entry(number, path)?.blob()
    }

    /// The path in version `to` of the file version `from` holds at `path`,
    /// following renames; `None` when `to` doesn't know the file.
    ///
    /// A file of a working-tree version is found in a base version at its path
    /// in the base, and the other way around.
    pub fn path_in(&self, from: u32, path: &str, to: u32) -> Option<String> {
        match (self.is_base(from), self.is_base(to)) {
            _ if from == to => self.entry(to, path).map(|_| path.to_owned()),
            (false, false) => self.followed(from, path, to),
            (true, true) => self.entry(to, path).map(|_| path.to_owned()),
            (false, true) => {
                let near = self.nearest_against(to, from)?;
                let there = self.followed(from, path, near)?;
                self.held(near)?.base_path(&there).map(ToOwned::to_owned)
            }
            (true, false) => {
                let base = self.version(to)?.base?;
                let key = self.path_in(from, path, base)?;
                self.held(to)?.at_base_path(&key).map(ToOwned::to_owned)
            }
        }
    }

    /// [`Review::path_in`] between two working-tree versions, one version at a
    /// time.
    ///
    /// A version in between that doesn't know the file leaves its path as it
    /// is.
    fn followed(&self, from: u32, path: &str, to: u32) -> Option<String> {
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
            let (here, next) = (self.held(pair[0].number)?, self.held(pair[1].number)?);
            if let Some(carried) = here.carried(&path, &next) {
                path = carried;
            }
        }
        self.entry(to, &path)?;

        Some(path)
    }

    /// The working-tree version comparing against the base version `base` that
    /// is nearest to version `number`.
    fn nearest_against(&self, base: u32, number: u32) -> Option<u32> {
        self.versions
            .iter()
            .filter(|version| version.base == Some(base))
            .map(|version| version.number)
            .min_by_key(|found| found.abs_diff(number))
    }

    /// Each file version `from` or version `to` lists, as its path in `from`
    /// and its path in `to`; `None` where the version doesn't know the file.
    ///
    /// The files of `to` come first, in the order it lists them.
    pub fn pairs(&self, from: u32, to: u32) -> Vec<(Option<String>, Option<String>)> {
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
