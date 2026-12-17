//! Folding generated files out of a list of changed files.
//!
//! [`fold_generated`] groups the files `.gitattributes` marks generated (see
//! [`generated_paths`]) into one entry per directory.
//! Before folding, [`keep_renames_from_visible`] keeps a file moved out of a
//! hand-maintained path listed, and [`unfold_requested`] exempts the files a
//! caller asked for by path.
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

    /// The path a renamed or copied file came from, in the same form as
    /// [`path`].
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

/// One entry of a listing of changed files.
#[derive(Debug)]
pub(super) enum Folded<'a, T> {
    File(&'a T),

    /// Generated files listed as one entry: a lone file under its own path,
    /// several under [`common_dir`].
    Generated(Vec<&'a T>),
}

/// List `files` in their order, folding the ones in `generated`.
///
/// A generated file is folded into the shallowest directory whose changed files
/// are all generated, and that directory's entry is listed where its first file
/// would be.
/// A generated file without such a directory, because every directory above it
/// also holds a change that is not generated, is listed on its own.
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

/// The paths whose attributes decide which of `files` are generated: each
/// file's path, and the path a renamed or copied file came from.
pub(super) fn attribute_paths<T: ChangedFile>(files: &[T]) -> Vec<&str> {
    files
        .iter()
        .flat_map(|file| iter::once(file.path()).chain(file.source()))
        .collect()
}

/// Remove from `generated` every renamed or copied file whose source is not
/// generated.
///
/// Such a file stays listed with its source, so a hand-maintained path moved
/// into a generated directory is not folded away with it.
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

/// Remove from `generated` the files a requested path asks for.
///
/// A requested path asks for the changed files it covers (the file it names, or
/// every file in the directory it names) when all of them are generated.
/// A directory that also holds changes that are not generated asks for nothing,
/// so its generated files stay folded.
/// Only a plain path covers files: a glob or other pathspec magic asks for
/// nothing.
pub(super) fn unfold_requested(
    requested: &[impl AsRef<str>],
    changed: &[&str],
    generated: &mut HashSet<String>,
) {
    let mut asked_for = Vec::new();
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

        // Decided against the full set, so a request covering files an
        // earlier request already asked for still sees them as generated.
        if !covered.is_empty() && covered.iter().all(|path| generated.contains(*path)) {
            asked_for.extend(covered);
        }
    }

    for path in asked_for {
        generated.remove(path);
    }
}

/// The path generated files folded into one entry are listed under, and the
/// notes that describe them.
///
/// A lone file is listed under its own path, and several under the deepest
/// directory they share, with a trailing slash and their count in the notes.
pub(super) fn generated_label<T: ChangedFile>(files: &[&T]) -> (String, Vec<String>) {
    match files {
        [file] => (file.path().to_owned(), vec!["generated".to_owned()]),
        _ => (format!("{}/", common_dir(files)), vec![
            "generated".to_owned(),
            format!("{} files", files.len()),
        ]),
    }
}

/// The deepest directory holding every one of `files`, without a trailing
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

/// Every directory above `path`, shallowest first.
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(index, _)| &path[..index])
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod tests;
