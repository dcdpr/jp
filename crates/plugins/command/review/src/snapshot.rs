//! Working-tree snapshots and version recording for reviews.
//!
//! [`Tree::record`] appends a new review version when the working tree differs
//! from the latest version, and [`Tree::changed`] reports whether recording
//! would produce a new version.
//!
//! Named-file reviews read each configured path directly.
//! Comparison reviews query a [`Compare`] backend ([`crate::compare`]) so files
//! join and leave the review dynamically as the working tree changes:
//!
//! - A newly differing file joins the working-tree version, and its base
//!   content is added to the base version.
//! - A file that no longer differs leaves the review unless it has an
//!   unresolved, undismissed comment.
//! - When the base content of a tracked file changes (for example after merging
//!   `main`), a new base version is recorded and the new working-tree version
//!   compares against it.
//!   The new base version retains entries for files that already left the
//!   change set.
//!
//! Comparisons ignore files inside the review store when the store lives in the
//! workspace, because recording a version writes to the store and would alter
//! the next comparison.
//!
//! Non-UTF-8 (binary) files are recorded by hash without storing their content.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io, mem,
    process::{Command, Stdio},
};

use camino::Utf8Path;
use chrono::{DateTime, Utc};

use crate::{
    anchor::Target,
    compare::{self, Compare, Side, command::Commands},
    model::{BASE_LABEL, FileContent, FileEntry, Files, Review, Status, Version},
    options::{Generated, Options},
    store::{self, Blobs},
    versions::VersionFiles,
};

/// Map from workspace-relative file path to its working-tree or base content
/// state.
pub type Contents = BTreeMap<String, Side>;

/// Workspace root and plugin options used to snapshot working-tree files.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tree<'a> {
    pub root: &'a Utf8Path,
    pub options: &'a Options,

    /// Review store directory, excluded from comparison change sets when inside
    /// `root`.
    pub store: &'a Utf8Path,
}

/// Staged snapshot ready to apply to a [`Review`].
#[derive(Debug, Default)]
pub(crate) struct Capture {
    files: Files,
    base: Option<Base>,
    texts: Vec<String>,
}

/// Base version associated with a captured comparison snapshot.
#[derive(Debug)]
enum Base {
    /// Reuse existing base version `number`, adding entries for newly joined
    /// files.
    Current { number: u32, joined: Files },

    /// Record a new base version because the base content changed.
    Moved(Files),
}

impl<'a> Tree<'a> {
    pub(crate) fn new(root: &'a Utf8Path, options: &'a Options, store: &'a Utf8Path) -> Self {
        Self {
            root,
            options,
            store,
        }
    }

    /// Snapshot the working tree and append a new version to `review` if it
    /// differs from the latest version, writing any new text blobs.
    ///
    /// Returns the version number matching the current working tree.
    pub(crate) fn record(
        &self,
        review: &mut Review,
        blobs: &Blobs,
        at: DateTime<Utc>,
    ) -> Result<u32, String> {
        self.capture(review)?.store(review, blobs, at)
    }

    /// Record the initial working-tree version on an unpersisted `review`,
    /// returning the text contents to write as blobs.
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

    /// Return `true` if the working tree differs from the latest version of
    /// `review` (including missing files), or if `review` has no versions.
    pub(crate) fn changed(&self, review: &Review) -> Result<bool, String> {
        Ok(self.capture(review)?.differs(review))
    }

    /// Capture the current working tree without mutating `review`.
    ///
    /// Returns an error when the root is not a directory, so the files of a
    /// removed checkout are not captured as deleted.
    fn capture(&self, review: &Review) -> Result<Capture, String> {
        ensure_exists(self.root)?;
        let Some(compared) = &review.comparison else {
            return self.capture_named_files(review);
        };
        let (name, comparison) = self.options.comparison(Some(&compared.name))?;
        let commands = Commands::new(&name, comparison, &compared.args)?;

        self.capture_comparison(review, &commands)
    }

    /// Capture a working-tree snapshot for a named-file review.
    fn capture_named_files(&self, review: &Review) -> Result<Capture, String> {
        let generated = self.options.generated();
        let mut capture = Capture::default();
        for (path, side) in working_tree(self.root, &review.paths)? {
            let entry = capture.entry(side, generated.matches(&path));
            capture.files.insert(path, entry);
        }

        Ok(capture)
    }

    /// Capture a working-tree and base snapshot from `source` for a comparison
    /// review.
    pub(crate) fn capture_comparison(
        &self,
        review: &Review,
        source: &dyn Compare,
    ) -> Result<Capture, String> {
        let generated = self.options.generated();
        let mut capture = Capture::default();
        let mut base_files = Files::new();
        // Exclude an in-workspace review store from the change set: recording a
        // version rewrites `review.json` while holding the store lock files,
        // which Windows refuses to read while locked.
        for change in source.changes(self.root, self.store_in_workspace())? {
            let base_path = change.renamed_from.as_ref().unwrap_or(&change.path);
            let before = capture.entry(change.before, generated.matches(base_path));
            // When a file is renamed away from a path and a new file is added
            // at that same path, the base entry belongs to the renamed file.
            if change.renamed_from.is_some() {
                base_files.insert(base_path.clone(), before);
            } else {
                base_files.entry(base_path.clone()).or_insert(before);
            }

            let mut after = capture.entry(change.after, generated.matches(&change.path));
            after.from = change.renamed_from;
            capture.files.insert(change.path, after);
        }

        if let Some(latest) = review.latest() {
            for reverted in self.reverted_files(review, latest, &capture.files)? {
                let entry = capture.entry(reverted.content, generated.matches(&reverted.path));
                let before = reverted.base.unwrap_or_else(|| entry.clone());
                base_files.entry(reverted.path.clone()).or_insert(before);
                if reverted.has_open_comment {
                    capture.files.insert(reverted.path, entry);
                }
            }
        }
        let mut base = Base::resolve(review, base_files);
        if let Base::Moved(base_files) = &mut base {
            self.keep_base_files(review, base_files, &mut capture)?;
        }
        capture.base = Some(base);

        Ok(capture)
    }

    /// Return the review store directory relative to the workspace root, or
    /// `None` if the store is outside the workspace.
    fn store_in_workspace(&self) -> Option<&'a Utf8Path> {
        self.store
            .strip_prefix(self.root)
            .ok()
            .filter(|store| !store.as_str().is_empty())
    }

    /// Copy entries from the current base version into `base_files` for files
    /// absent from `base_files` because they already left the change set.
    ///
    /// Because those files match the base, their current working-tree content
    /// supplies their entry in the new base version.
    fn keep_base_files(
        &self,
        review: &Review,
        base_files: &mut Files,
        capture: &mut Capture,
    ) -> Result<(), String> {
        let current = review
            .latest()
            .and_then(|latest| latest.base)
            .and_then(|base| review.version(base));
        let Some(current) = current else {
            return Ok(());
        };

        let generated = self.options.generated();
        for (path, known) in &current.files {
            if base_files.contains_key(path) {
                continue;
            }
            let side = read_compared_file(self.root, path)?;
            let entry = reuse_binary_base_entry(Some(known), &side)
                .unwrap_or_else(|| capture.entry(side, generated.matches(path)));
            base_files.insert(path.clone(), entry);
        }

        Ok(())
    }

    /// Collect files listed in `latest` that are absent from `files` because
    /// they no longer differ from the base.
    ///
    /// Files renamed to another path present in `files` are excluded.
    fn reverted_files(
        &self,
        review: &Review,
        latest: &Version,
        files: &Files,
    ) -> Result<Vec<RevertedFile>, String> {
        let Some(latest_files) = review.version_files(latest.number) else {
            return Ok(vec![]);
        };
        let next = VersionFiles {
            files,
            base: latest_files.base,
        };
        let commented = commented_files(review, latest.number);

        let mut reverted = vec![];
        for path in latest
            .files
            .keys()
            .filter(|path| !files.contains_key(*path))
        {
            let resolved = latest_files.resolve_path_in(path, &next);
            if resolved
                .as_ref()
                .is_some_and(|path| files.contains_key(path))
            {
                continue;
            }
            let target = resolved.unwrap_or_else(|| path.clone());
            let side = read_compared_file(self.root, &target)?;
            let known = latest_files.base.and_then(|base| base.get(&target));
            let base = reuse_binary_base_entry(known, &side);
            reverted.push(RevertedFile {
                has_open_comment: commented.contains(path),
                path: target,
                content: side,
                base,
            });
        }

        Ok(reverted)
    }
}

/// File that no longer differs from the base in the latest comparison.
struct RevertedFile {
    path: String,
    content: Side,

    /// Existing base entry preserved when a comparison-supplied binary hash
    /// cannot be reconstructed from disk.
    base: Option<FileEntry>,

    /// Whether an unresolved, undismissed comment keeps this file in the
    /// review.
    has_open_comment: bool,
}

/// Read workspace-relative `path` under `root` for a comparison review,
/// returning symbolic links as their target path.
fn read_compared_file(root: &Utf8Path, path: &str) -> Result<Side, String> {
    Ok(compare::read_file(root, path)?.map_or(Side::Absent, side_from_bytes))
}

/// Reuse the base binary [`FileEntry`] when both `known` and `side` are binary.
///
/// Comparison diffs identify binary base files by VCS object hash, which cannot
/// be compared with or reconstructed from a working-tree SHA-256.
fn reuse_binary_base_entry(known: Option<&FileEntry>, side: &Side) -> Option<FileEntry> {
    known
        .filter(|known| known.is_binary() && matches!(side, Side::Binary(_)))
        .cloned()
}

/// Return the paths in version `number` that have at least one unresolved,
/// undismissed comment.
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
    /// Decide whether `base_files` can extend the latest base version or
    /// requires recording a new base version because an existing base entry
    /// changed.
    fn resolve(review: &Review, base_files: Files) -> Self {
        let current = review
            .latest()
            .and_then(|latest| latest.base)
            .and_then(|base| review.version(base));
        let Some(current) = current else {
            return Self::Moved(base_files);
        };

        let moved = base_files.iter().any(|(path, entry)| {
            current
                .files
                .get(path)
                .is_some_and(|known| known.content != entry.content)
        });
        if moved {
            return Self::Moved(base_files);
        }

        Self::Current {
            number: current.number,
            joined: base_files
                .into_iter()
                .filter(|(path, _)| !current.files.contains_key(path))
                .collect(),
        }
    }
}

impl Capture {
    /// Build a [`FileEntry`] for `side`, staging text content for blob storage.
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

    /// Return `true` if applying this capture would record a new version or
    /// extend the base version of `review`.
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

    /// Write staged blobs and apply this capture to `review` if it differs from
    /// the latest version, returning the resulting version number.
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

    /// Apply this capture to `review`, recording or extending the base version
    /// before appending the working-tree version when files changed.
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
            _ => review.record_with_base(self.files, base, at),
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
///
/// Returns an error when `root` is not a directory, so the files of a removed
/// checkout are not read as deleted.
/// Errors report the tracked relative path rather than the checkout path.
pub fn working_tree(root: &Utf8Path, paths: &[String]) -> Result<Contents, String> {
    ensure_exists(root)?;

    paths
        .iter()
        .map(|path| Ok((path.clone(), read_optional_file(root, path)?)))
        .collect()
}

/// Return an error unless the checkout root `root` is a directory.
fn ensure_exists(root: &Utf8Path) -> Result<(), String> {
    if root.is_dir() {
        return Ok(());
    }

    Err("The checkout directory no longer exists.".to_owned())
}

/// Read `path` (relative to `root`) as UTF-8 text, a SHA-256-hashed binary
/// entry, or [`Side::Absent`] if missing.
fn read_optional_file(root: &Utf8Path, path: &str) -> Result<Side, String> {
    match fs::read(root.join(path)) {
        Ok(bytes) => Ok(side_from_bytes(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Side::Absent),
        Err(error) => Err(format!("Cannot read {path}: {error}")),
    }
}

/// Classify raw bytes as UTF-8 text or a SHA-256-hashed binary entry.
fn side_from_bytes(bytes: Vec<u8>) -> Side {
    match String::from_utf8(bytes) {
        Ok(text) => Side::Text(text),
        Err(error) => Side::Binary(store::hash_bytes(error.as_bytes())),
    }
}

/// Convert `contents` into a version manifest and text blobs to persist,
/// flagging paths that match `generated`.
pub(crate) fn manifest(contents: Contents, generated: &Generated) -> (Files, Vec<String>) {
    let mut capture = Capture::default();
    for (path, side) in contents {
        let entry = capture.entry(side, generated.matches(&path));
        capture.files.insert(path, entry);
    }

    (capture.files, capture.texts)
}

/// Run `command` in `root` for each path in `paths` (substituting `{path}` in
/// arguments) and return its output per file.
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

    Ok(side_from_bytes(output.stdout))
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
