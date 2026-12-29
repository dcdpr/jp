//! Writing a suggestion's replacement into a workspace file: finding the text
//! it replaces in the working tree, and replacing the file whole.
//!
//! [`crate::apply`] splices the text.
//! `review_apply` ([`crate::tool`]) writes the reviewer's suggestions with this
//! module, and `jp review apply` ([`crate::suggested`]) the assistant's.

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

/// The bytes the text `range` of `path` covered in version `written` takes in
/// version `now`; `None` when the text changed since, so it no longer stands
/// there as it was written.
pub(crate) fn standing(
    review: &Review,
    blobs: &Blobs,
    path: &str,
    range: Range,
    written: u32,
    now: u32,
) -> Result<Option<ops::Range<usize>>, String> {
    let Some(old) = review
        .blob(written, path)
        .map(|name| blobs.get(name))
        .transpose()?
    else {
        return Ok(None);
    };
    let new = review
        .blob(now, path)
        .map(|name| blobs.get(name))
        .transpose()?
        .ok_or_else(|| format!("{path} is missing from the working tree."))?;
    let (old, new) = (Text::new(&old), Text::new(&new));
    let Some(projected) = LineMap::new(&old, &new).project(range) else {
        return Ok(None);
    };
    // Table rows compare with their padding collapsed, so lines can match whose
    // bytes don't; a suggestion replaces exactly the text it was written on.
    if new.excerpt(projected) != old.excerpt(range) {
        return Ok(None);
    }

    Ok(new.bytes(projected))
}

/// Replace `path`, under `root`, with `text`, when it holds `base`.
///
/// The new text goes to a file beside the one it replaces, with the same
/// permissions, and is renamed over it; a symlink is followed, so the file it
/// points to is the one replaced.
/// A write can still land between the read and the replacement: nothing that
/// edits the file takes a lock.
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
