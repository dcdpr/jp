//! Writing a suggestion's replacement into a workspace file.
//!
//! Locates the unchanged target range in the working tree and atomically
//! replaces the file.
//! [`crate::apply`] handles text splicing; both `review_apply`
//! ([`crate::tool`]) and `jp review apply` ([`crate::suggested`]) write files
//! through this module.

use std::{
    fs::{self, File},
    io::{self, Write as _},
    ops,
};

use camino::Utf8Path;

use crate::{
    model::Review,
    store::Blobs,
    text::{LineMap, Range, Text},
};

/// Return the UTF-8 byte range in `target_version` corresponding to `range` in
/// `source_version` of `path`, with the path the file has in `target_version`,
/// or `None` if the target text has changed.
pub(crate) fn unchanged_byte_range(
    review: &Review,
    blobs: &Blobs,
    path: &str,
    range: Range,
    source_version: u32,
    target_version: u32,
) -> Result<Option<(String, ops::Range<usize>)>, String> {
    let Some(old) = review
        .blob(source_version, path)
        .map(|name| blobs.get(name))
        .transpose()?
    else {
        return Ok(None);
    };
    let missing = || format!("{path} is missing from the working tree.");
    let there = review
        .path_in(source_version, path, target_version)
        .ok_or_else(missing)?;
    let new = review
        .blob(target_version, &there)
        .map(|name| blobs.get(name))
        .transpose()?
        .ok_or_else(missing)?;
    let (old, new) = (Text::new(&old), Text::new(&new));
    let Some(projected) = LineMap::new(&old, &new).project(range) else {
        return Ok(None);
    };
    // Table rows compare with collapsed padding, so lines can match even when
    // their bytes differ; a suggestion must match its target text verbatim.
    if new.excerpt(projected) != old.excerpt(range) {
        return Ok(None);
    }

    Ok(new.bytes(projected).map(|bytes| (there, bytes)))
}

/// Atomically replace `path` under `root` with `text` if its current contents
/// still equal `base`.
///
/// Writes to a sibling temporary file with the original permissions and renames
/// it over the target (following symlinks).
/// Another writer can still race between the read and rename because no file
/// lock is held.
pub(crate) fn replace(root: &Utf8Path, path: &str, base: &str, text: &str) -> Result<(), String> {
    let unread = |error: io::Error| format!("{path} couldn't be read: {error}");
    let target = root.join(path).canonicalize_utf8().map_err(unread)?;
    let held = fs::read_to_string(&target).map_err(unread)?;
    if held != base {
        return Err(format!(
            "{path} changed while the suggestions were applied; apply them again."
        ));
    }

    let permissions = fs::metadata(&target).map_err(unread)?.permissions();
    let name = target.file_name().unwrap_or(path);
    let temp = target.with_file_name(format!(".{name}.review-apply"));
    let replaced = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::set_permissions(&temp, permissions))
        .and_then(|()| fs::rename(&temp, &target));

    replaced.map_err(|error| {
        drop(fs::remove_file(&temp));
        format!("{path} couldn't be written: {error}")
    })
}
