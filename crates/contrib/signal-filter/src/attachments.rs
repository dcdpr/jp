//! Resolves local file paths for attachments saved by `signal-cli`.
//!
//! `signal-cli` saves each attachment in its attachments directory under the
//! attachment's `id`, and optionally saves a preview alongside it as
//! `<id>.preview`.
//! Link preview images, quoted attachment thumbnails, and shared contact
//! avatars follow the same layout.

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde_json::Value;

/// JSON Pointer pairs `(array_pointer, id_pointer)` locating saved attachment
/// IDs within a `dataMessage`.
const SAVED_FILE_POINTERS: [(&str, &str); 4] = [
    ("/attachments", "/id"),
    ("/previews", "/image/id"),
    ("/quote/attachments", "/thumbnail/id"),
    ("/contacts", "/avatar/attachment/id"),
];

/// Returns `signal-cli`'s default attachments directory:
/// `$XDG_DATA_HOME/signal-cli/attachments`, falling back to
/// `$HOME/.local/share/signal-cli/attachments`.
///
/// `var` looks up an environment variable; empty values are treated as unset.
/// Returns `None` if neither variable is set.
pub fn default_dir(var: impl Fn(&str) -> Option<String>) -> Option<Utf8PathBuf> {
    let non_empty = |name: &str| var(name).filter(|value| !value.is_empty());
    let data = non_empty("XDG_DATA_HOME")
        .map(Utf8PathBuf::from)
        .or_else(|| non_empty("HOME").map(|home| Utf8PathBuf::from(home).join(".local/share")))?;

    Some(data.join("signal-cli/attachments"))
}

/// Resolves `id` to a file path inside `dir`, returning `None` if `id` is not a
/// single safe filename.
///
/// `signal-cli` names saved files using the server attachment ID followed by
/// the original extension, which may contain spaces or non-ASCII characters.
/// Rejects empty strings, leading dots, path separators, and NUL bytes so the
/// resolved path cannot escape `dir`.
#[must_use]
pub fn path(dir: &Utf8Path, id: &str) -> Option<Utf8PathBuf> {
    let mut components = Utf8Path::new(id).components();
    let single = !id.starts_with('.')
        && !id.contains(['/', '\\', '\0'])
        && matches!(
            (components.next(), components.next()),
            (Some(Utf8Component::Normal(_)), None)
        );

    single.then(|| dir.join(id))
}

/// Collects all local file paths that `signal-cli` saves in `dir` for `data`
/// (attachments, link preview images, quoted attachment thumbnails, and shared
/// contact avatars).
///
/// Each file may also have a paired [`preview`] file.
/// Attachment IDs rejected by [`path`] are omitted.
#[must_use]
pub fn saved_files(data: &Value, dir: &Utf8Path) -> Vec<Utf8PathBuf> {
    SAVED_FILE_POINTERS
        .iter()
        .flat_map(|(list, id)| {
            data.pointer(list)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(move |item| item.pointer(id).and_then(Value::as_str))
        })
        .filter_map(|id| path(dir, id))
        .collect()
}

/// Returns the preview path `<file>.preview` associated with `file`.
#[must_use]
pub fn preview(file: &Utf8Path) -> Utf8PathBuf {
    Utf8PathBuf::from(format!("{file}.preview"))
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
