//! Path normalization and resolution for tracked review files.
//!
//! Tracked files are stored as `/`-separated paths relative to the workspace
//! root regardless of the working directory.
//! User-supplied paths are resolved relative to the current working directory
//! first, then relative to the workspace root.

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};

/// Resolve `typed` against `base`, normalize `.` and `..` components lexically,
/// and return the `/`-separated path relative to `root` (e.g. `"docs/a.md"`).
///
/// Returns `None` if the resolved path is `root` itself or lies outside `root`.
pub fn relative(root: &Utf8Path, base: &Utf8Path, typed: &str) -> Option<String> {
    let path = normalize(&base.join(typed))?;
    let parts: Vec<&str> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|component| component.as_str())
        .collect();

    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Return whether `path` is `root` or lies inside it after normalizing `.` and
/// `..` components lexically.
pub fn within(root: &Utf8Path, path: &Utf8Path) -> bool {
    normalize(path).is_some_and(|path| path.starts_with(root))
}

/// Normalize `.` and `..` components in `path` lexically.
///
/// Returns `None` if a `..` component traverses above the start of `path`.
fn normalize(path: &Utf8Path) -> Option<Utf8PathBuf> {
    let mut normalized = Utf8PathBuf::new();
    for component in path.components() {
        match component {
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            other => normalized.push(other),
        }
    }

    Some(normalized)
}

/// Resolve `typed` to an existing file relative to `root`, checking `cwd` first
/// and then `root`.
pub fn existing(root: &Utf8Path, cwd: &Utf8Path, typed: &str) -> Result<String, String> {
    existing_in(root, root, cwd, typed)
}

/// Resolve `typed` against `cwd` first and then `root`, returning the path
/// relative to `root` of the first candidate that is a file under `files_root`.
///
/// `files_root` is the root of the checkout holding the files, which differs
/// from `root` when a command runs in another checkout of the workspace.
/// A path relative to one checkout root names the same file under every
/// checkout root.
pub fn existing_in(
    files_root: &Utf8Path,
    root: &Utf8Path,
    cwd: &Utf8Path,
    typed: &str,
) -> Result<String, String> {
    let candidates: Vec<String> = [cwd, root]
        .into_iter()
        .filter_map(|base| relative(root, base, typed))
        .collect();

    if let Some(found) = candidates
        .iter()
        .find(|path| files_root.join(path).is_file())
    {
        return Ok(found.clone());
    }

    Err(if candidates.is_empty() {
        format!("{typed} is outside the workspace.")
    } else {
        format!("No file at {typed}.")
    })
}

/// Resolve `typed` to a tracked path, checking `cwd` first and then `root`.
///
/// `resolve` maps a workspace-relative path to its current tracked path, or
/// returns `None` if untracked.
pub fn tracked(
    root: &Utf8Path,
    cwd: &Utf8Path,
    typed: &str,
    resolve: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    [cwd, root]
        .into_iter()
        .filter_map(|base| relative(root, base, typed))
        .find_map(|path| resolve(&path))
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
