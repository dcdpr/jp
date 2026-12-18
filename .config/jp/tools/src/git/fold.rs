//! Folding generated files out of a list of changed files.
//!
//! [`fold_generated`] groups files marked generated in `.gitattributes` (see
//! [`generated_paths`]) into one entry per directory.
//! Before folding, [`keep_renames_from_visible`] keeps files renamed from
//! non-generated paths visible, and [`unfold_requested`] exempts files the
//! caller requested by path.
//!
//! [`generated_paths`]: super::attributes::generated_paths

use std::{
    collections::{HashMap, HashSet},
    iter,
};

/// A changed file in a listing.
pub(super) trait ChangedFile {
    /// The file's path relative to the repository root, with `/` separators.
    fn path(&self) -> &str;

    /// Source path of a renamed or copied file, formatted like [`path`].
    ///
    /// [`path`]: Self::path
    fn source(&self) -> Option<&str> {
        None
    }
}

impl ChangedFile for String {
    fn path(&self) -> &str {
        self
    }
}

/// One entry in a folded file listing.
#[derive(Debug)]
pub(super) enum Folded<'a, T> {
    File(&'a T),

    /// Generated files collapsed into one entry: a single file keeps its own
    /// path, while multiple files are grouped under [`common_dir`].
    Generated(Vec<&'a T>),
}

/// Group generated files from `files` into folded entries, preserving order.
///
/// Each generated file is folded into the shallowest ancestor directory whose
/// changed files are all generated, placed at the position of its first file.
/// A generated file whose ancestor directories all contain non-generated
/// changes is emitted as a single-file [`Folded::Generated`] entry.
pub(super) fn fold_generated<'a, T: ChangedFile>(
    files: &'a [T],
    generated: &HashSet<String>,
) -> Vec<Folded<'a, T>> {
    let visible_dirs: HashSet<&str> = files
        .iter()
        .filter(|file| !generated.contains(file.path()))
        .flat_map(|file| ancestors(file.path()))
        .collect();

    let mut listed = Vec::new();
    let mut folds: HashMap<&str, usize> = HashMap::new();
    for file in files {
        if !generated.contains(file.path()) {
            listed.push(Folded::File(file));
            continue;
        }

        let Some(dir) = ancestors(file.path()).find(|dir| !visible_dirs.contains(dir)) else {
            listed.push(Folded::Generated(vec![file]));
            continue;
        };

        if let Some(&index) = folds.get(dir)
            && let Some(Folded::Generated(group)) = listed.get_mut(index)
        {
            group.push(file);
        } else {
            folds.insert(dir, listed.len());
            listed.push(Folded::Generated(vec![file]));
        }
    }

    listed
}

/// Collect every path and rename/copy source path from `files` for attribute
/// lookup.
pub(super) fn attribute_paths<T: ChangedFile>(files: &[T]) -> Vec<&str> {
    files
        .iter()
        .flat_map(|file| iter::once(file.path()).chain(file.source()))
        .collect()
}

/// Remove from `generated` any renamed or copied file whose source path is not
/// generated.
///
/// This keeps files moved out of hand-maintained paths visible instead of
/// folding them into the destination directory.
pub(super) fn keep_renames_from_visible<T: ChangedFile>(
    files: &[T],
    generated: &mut HashSet<String>,
) {
    let visible: Vec<&str> = files
        .iter()
        .filter(|file| {
            file.source()
                .is_some_and(|source| !generated.contains(source))
        })
        .map(ChangedFile::path)
        .collect();

    for path in visible {
        generated.remove(path);
    }
}

/// Remove from `generated` any files explicitly matched by `requested`.
///
/// A requested path unfolds its matching changed files (an exact file match, or
/// every changed file under a requested directory) only when all matched files
/// are generated.
/// A directory that also contains non-generated changes unfolds nothing.
/// Only literal paths match; globs and git pathspec magic are ignored.
pub(super) fn unfold_requested(
    requested: &[impl AsRef<str>],
    changed: &[&str],
    generated: &mut HashSet<String>,
) {
    let mut to_unfold = Vec::new();
    for request in requested {
        let request = request
            .as_ref()
            .trim_start_matches("./")
            .trim_end_matches('/');
        let request = if request == "." { "" } else { request };

        let covered: Vec<&str> = changed
            .iter()
            .copied()
            .filter(|path| *path == request || is_under(path, request))
            .collect();

        // Evaluate every request against the unmodified `generated` set so that
        // overlapping requests still see files unfolded by an earlier request
        // as generated.
        if !covered.is_empty() && covered.iter().all(|path| generated.contains(*path)) {
            to_unfold.extend(covered);
        }
    }

    for path in to_unfold {
        generated.remove(path);
    }
}

/// Return the display label and base notes for a group of folded generated
/// files.
///
/// A single file uses its own path with `["generated"]`.
/// Multiple files use their deepest shared directory with a trailing `/` and
/// `["generated", "<N> files"]`.
pub(super) fn generated_label<T: ChangedFile>(files: &[&T]) -> (String, Vec<String>) {
    match files {
        [file] => (file.path().to_owned(), vec!["generated".to_owned()]),
        _ => (format!("{}/", common_dir(files)), vec![
            "generated".to_owned(),
            format!("{} files", files.len()),
        ]),
    }
}

/// Return the deepest shared ancestor directory of `files`, without a trailing
/// slash.
pub(super) fn common_dir<'a, T: ChangedFile>(files: &[&'a T]) -> &'a str {
    let Some(first) = files.first() else {
        return "";
    };

    let mut dir = parent(first.path());
    for file in files {
        while !is_under(file.path(), dir) {
            dir = parent(dir);
        }
    }

    dir
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn is_under(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Yield each ancestor directory of `path`, shallowest first.
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(index, _)| &path[..index])
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod tests;
