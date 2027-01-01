//! Recording the working tree as versions of a review.
//!
//! [`Tree::record`] records what the working tree holds of a review's files as
//! a new version when it differs from the latest one, and [`Tree::changed`]
//! says whether it would.
//! A review of named files reads each named path.
//! A review of a comparison asks the comparison which files differ from the
//! base ([`crate::compare`]), so files join and leave the review as the working
//! tree changes:
//!
//! - A file that starts to differ joins: the version lists it, and the base
//!   version gains what the base holds of it.
//! - A file that stops differing leaves, unless a comment that isn't resolved
//!   is on it.
//! - When the base holds something other than the base version recorded for a
//!   file, the base moved: it is recorded as a new base version, which the new
//!   version compares against.
//!
//! A file that isn't UTF-8 text is recorded by its hash alone.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io, mem,
    process::{Command, Stdio},
};

use camino::Utf8Path;
use chrono::{DateTime, Utc};

use crate::{
    anchor::Target,
    compare::{Compare, Side, command::Commands},
    model::{BASE_LABEL, FileContent, FileEntry, Files, Review, Status, Version},
    options::{Generated, Options},
    store::{self, Blobs},
    versions::Held,
};

/// Map from a file's path to what it holds in the working tree or the base.
pub type Contents = BTreeMap<String, Side>;

/// The working tree of a workspace, and the options saying how to read it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tree<'a> {
    /// The workspace root, which a review's paths are relative to.
    pub root: &'a Utf8Path,

    /// The options holding the comparisons a review can follow, and the
    /// patterns of generated files.
    pub options: &'a Options,
}

/// What recording the working tree adds to a review.
#[derive(Debug, Default)]
pub(crate) struct Capture {
    /// The files of the version to record.
    files: Files,

    /// The base version the version compares against; `None` for a review of
    /// named files.
    base: Option<Base>,

    /// The text of each file the versions name a blob for.
    texts: Vec<String>,
}

/// The base version a captured version compares against.
#[derive(Debug)]
enum Base {
    /// The base version with this number, which gains these entries: the base
    /// of each file that joined.
    Current { number: u32, joined: Files },

    /// A base version to record, holding these entries.
    Moved(Files),
}

impl<'a> Tree<'a> {
    pub(crate) fn new(root: &'a Utf8Path, options: &'a Options) -> Self {
        Self { root, options }
    }

    /// Record the working tree as a new version of `review` when it differs
    /// from the latest one, writing the blobs the version names.
    ///
    /// Returns the number of the version matching the working tree.
    pub(crate) fn record(
        &self,
        review: &mut Review,
        blobs: &Blobs,
        at: DateTime<Utc>,
    ) -> Result<u32, String> {
        self.capture(review)?.store(review, blobs, at)
    }

    /// Record the working tree as the next version of `review`, which isn't
    /// stored yet, returning the text of each file the version names a blob
    /// for.
    pub(crate) fn start(
        &self,
        review: &mut Review,
        at: DateTime<Utc>,
    ) -> Result<Vec<String>, String> {
        let mut capture = self.capture(review)?;
        let texts = mem::take(&mut capture.texts);
        capture.apply(review, at);

        Ok(texts)
    }

    /// Whether the working tree holds anything other than the latest version of
    /// `review`, a file gone missing included; `true` for a review with no
    /// versions.
    pub(crate) fn changed(&self, review: &Review) -> Result<bool, String> {
        Ok(self.capture(review)?.differs(review))
    }

    /// What recording the working tree would add to `review`.
    fn capture(&self, review: &Review) -> Result<Capture, String> {
        let Some(compared) = &review.comparison else {
            return self.named(review);
        };
        let (name, comparison) = self.options.comparison(Some(&compared.name))?;
        let commands = Commands::new(&name, comparison, &compared.args)?;

        self.compared(review, &commands)
    }

    /// [`Tree::capture`] for a review of named files.
    fn named(&self, review: &Review) -> Result<Capture, String> {
        let generated = self.options.generated();
        let mut capture = Capture::default();
        for (path, side) in working_tree(self.root, &review.paths)? {
            let entry = capture.entry(side, generated.matches(&path));
            capture.files.insert(path, entry);
        }

        Ok(capture)
    }

    /// [`Tree::capture`] for a review of the comparison `source` reads.
    pub(crate) fn compared(
        &self,
        review: &Review,
        source: &dyn Compare,
    ) -> Result<Capture, String> {
        let generated = self.options.generated();
        let mut capture = Capture::default();
        // What the base holds of each file, by its path in the base.
        let mut expected = Files::new();
        for change in source.changes(self.root)? {
            let base_path = change.renamed_from.as_ref().unwrap_or(&change.path);
            let before = capture.entry(change.before, generated.matches(base_path));
            expected.insert(base_path.clone(), before);

            let mut after = capture.entry(change.after, generated.matches(&change.path));
            after.from = change.renamed_from;
            capture.files.insert(change.path, after);
        }

        if let Some(latest) = review.latest() {
            for left in self.left(review, latest, &capture.files)? {
                let entry = capture.entry(left.held, generated.matches(&left.path));
                let before = left.base.unwrap_or_else(|| entry.clone());
                expected.entry(left.path.clone()).or_insert(before);
                if left.commented {
                    capture.files.insert(left.path, entry);
                }
            }
        }
        capture.base = Some(Base::of(review, expected));

        Ok(capture)
    }

    /// The files `latest` lists that `files`, the comparison's, no longer
    /// holds: each stopped differing from the base.
    ///
    /// A file renamed to one `files` holds didn't leave.
    fn left(&self, review: &Review, latest: &Version, files: &Files) -> Result<Vec<Left>, String> {
        let Some(held) = review.held(latest.number) else {
            return Ok(vec![]);
        };
        let next = Held {
            files,
            base: held.base,
        };
        let commented = commented_files(review, latest.number);

        let mut left = vec![];
        for path in latest
            .files
            .keys()
            .filter(|path| !files.contains_key(*path))
        {
            let carried = held.carried(path, &next);
            if carried
                .as_ref()
                .is_some_and(|path| files.contains_key(path))
            {
                continue;
            }
            let target = carried.unwrap_or_else(|| path.clone());
            let side = read(&self.root.join(&target))?;
            // A binary file's base is identified by the comparison, in a hash
            // the file's own can't be compared with.
            let known = held.base.and_then(|base| base.get(&target));
            let base = known
                .filter(|known| known.is_binary() && matches!(side, Side::Binary(_)))
                .cloned();
            left.push(Left {
                commented: commented.contains(path),
                path: target,
                held: side,
                base,
            });
        }

        Ok(left)
    }
}

/// A file that stopped differing from the base.
struct Left {
    /// The file's path now.
    path: String,

    /// What the working tree holds of it, which the base holds too.
    held: Side,

    /// The base version's entry for the file, when it says more than `held`.
    base: Option<FileEntry>,

    /// Whether a comment that isn't resolved is on the file, which keeps it in
    /// the review.
    commented: bool,
}

/// The paths, in version `number` of `review`, of the files a comment that is
/// neither resolved nor dismissed is on.
fn commented_files(review: &Review, number: u32) -> BTreeSet<String> {
    review
        .comments
        .iter()
        .filter(|comment| !matches!(comment.status(), Status::Resolved | Status::Dismissed))
        .filter_map(|comment| match &comment.content.anchor.target {
            Target::Review => None,
            Target::File(path) | Target::Range(path, _) => {
                review.path_in(comment.content.anchor.version, path, number)
            }
        })
        .collect()
}

impl Base {
    /// The base version a version of `review` compares against when the base
    /// holds `expected`: the latest version's, unless it recorded something
    /// else for one of the files.
    fn of(review: &Review, expected: Files) -> Self {
        let current = review
            .latest()
            .and_then(|latest| latest.base)
            .and_then(|base| review.version(base));
        let Some(current) = current else {
            return Self::Moved(expected);
        };

        let moved = expected.iter().any(|(path, entry)| {
            current
                .files
                .get(path)
                .is_some_and(|known| known.content != entry.content)
        });
        if moved {
            return Self::Moved(expected);
        }

        Self::Current {
            number: current.number,
            joined: expected
                .into_iter()
                .filter(|(path, _)| !current.files.contains_key(path))
                .collect(),
        }
    }
}

impl Capture {
    /// The entry a version holds for a file holding `side`, whose text is kept
    /// for its blob.
    fn entry(&mut self, side: Side, generated: bool) -> FileEntry {
        let content = match side {
            Side::Absent => FileContent::Absent,
            Side::Binary(hash) => FileContent::Binary(hash),
            Side::Text(text) => {
                let hash = store::hash(&text);
                self.texts.push(text);
                FileContent::Text(hash)
            }
        };

        FileEntry {
            content,
            from: None,
            generated,
        }
    }

    /// Whether the capture holds anything the latest version of `review` and
    /// its base version don't.
    fn differs(&self, review: &Review) -> bool {
        let Some(latest) = review.latest() else {
            return true;
        };

        match &self.base {
            Some(Base::Moved(_)) => true,
            Some(Base::Current { joined, .. }) => !joined.is_empty() || latest.files != self.files,
            None => latest.files != self.files,
        }
    }

    /// Record the capture in `review` when it differs from the latest version,
    /// writing its blobs first, and return the number of the version holding
    /// what was captured.
    pub(crate) fn store(
        self,
        review: &mut Review,
        blobs: &Blobs,
        at: DateTime<Utc>,
    ) -> Result<u32, String> {
        if let Some(latest) = review.latest().filter(|_| !self.differs(review)) {
            return Ok(latest.number);
        }
        for text in &self.texts {
            blobs.put(text)?;
        }

        Ok(self.apply(review, at))
    }

    /// Record the capture in `review`: its base version when the base moved,
    /// then its files as the next version, returning that version's number.
    ///
    /// A capture whose files the latest version already holds against the same
    /// base records no version, and returns the latest.
    fn apply(self, review: &mut Review, at: DateTime<Utc>) -> u32 {
        let base = match self.base {
            None => return review.record(self.files, None, at),
            Some(Base::Moved(files)) => review.record(files, Some(BASE_LABEL), at),
            Some(Base::Current { number, joined }) => {
                let base = review
                    .versions
                    .iter_mut()
                    .find(|version| version.number == number);
                if let Some(base) = base {
                    base.files.extend(joined);
                }
                number
            }
        };

        match review.latest() {
            Some(latest) if latest.base == Some(base) && latest.files == self.files => {
                latest.number
            }
            _ => review.record_against(self.files, base, at),
        }
    }
}

/// Return tracked paths (relative to `root`) where no file exists in the
/// working tree (deleted, moved, or replaced by a directory).
pub fn missing(root: &Utf8Path, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| !root.join(path).is_file())
        .cloned()
        .collect()
}

/// Read each path in `paths` (relative to `root`) from the working tree.
pub fn working_tree(root: &Utf8Path, paths: &[String]) -> Result<Contents, String> {
    paths
        .iter()
        .map(|path| Ok((path.clone(), read(&root.join(path))?)))
        .collect()
}

/// What the file at `path` holds: text, the hash of content that isn't UTF-8,
/// or nothing when there is no file.
fn read(path: &Utf8Path) -> Result<Side, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(side(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Side::Absent),
        Err(error) => Err(format!("{path}: {error}")),
    }
}

/// `bytes` as what a file holds: text when they are UTF-8, and their hash
/// otherwise.
fn side(bytes: Vec<u8>) -> Side {
    match String::from_utf8(bytes) {
        Ok(text) => Side::Text(text),
        Err(error) => Side::Binary(store::hash_bytes(error.as_bytes())),
    }
}

/// What each file in `contents` is recorded as, and the text of each file
/// recorded by its blob.
///
/// A file whose path matches `generated` is marked as generated.
pub(crate) fn manifest(contents: Contents, generated: &Generated) -> (Files, Vec<String>) {
    let mut capture = Capture::default();
    for (path, side) in contents {
        let entry = capture.entry(side, generated.matches(&path));
        capture.files.insert(path, entry);
    }

    (capture.files, capture.texts)
}

/// Run `command` in `root` for each path in `paths` (substituting `{path}` in
/// arguments) and return what it prints per file.
///
/// Files for which the command exits non-zero map to [`Side::Absent`]; returns
/// an error if the program itself cannot be spawned.
pub fn base(root: &Utf8Path, command: &[String], paths: &[String]) -> Result<Contents, String> {
    let (program, args) = command
        .split_first()
        .ok_or("`plugins.command.review.options.base` names no program to run.")?;

    paths
        .iter()
        .map(|path| Ok((path.clone(), base_of(root, program, args, path)?)))
        .collect()
}

fn base_of(root: &Utf8Path, program: &str, args: &[String], path: &str) -> Result<Side, String> {
    let output = Command::new(program)
        .args(args.iter().map(|arg| arg.replace("{path}", path)))
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("The `base` command, `{program}`, couldn't run: {error}"))?;

    if !output.status.success() {
        return Ok(Side::Absent);
    }

    Ok(side(output.stdout))
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
