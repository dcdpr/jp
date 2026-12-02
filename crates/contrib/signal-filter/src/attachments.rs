//! Where `signal-cli` saves the files of a received message.
//!
//! `signal-cli` saves each attachment in its attachments directory under the
//! attachment's `id`, and a preview, when the message carries one, beside it as
//! `<id>.preview`.
//! Link preview images, thumbnails of quoted attachments, and shared contacts'
//! avatars are saved the same way.

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde_json::Value;

/// Where in a data message `signal-cli` names the files it saves: each list,
/// and where in a list item the file's `id` sits.
const SAVED: [(&str, &str); 4] = [
    ("/attachments", "/id"),
    ("/previews", "/image/id"),
    ("/quote/attachments", "/thumbnail/id"),
    ("/contacts", "/avatar/attachment/id"),
];

/// `signal-cli`'s default attachments directory, under its data directory:
/// `$XDG_DATA_HOME/signal-cli/attachments`, or
/// `$HOME/.local/share/signal-cli/attachments`.
///
/// `var` looks up an environment variable; an empty value counts as unset.
/// Returns `None` when neither variable is set.
pub fn default_dir(var: impl Fn(&str) -> Option<String>) -> Option<Utf8PathBuf> {
    let non_empty = |name: &str| var(name).filter(|value| !value.is_empty());
    let data = non_empty("XDG_DATA_HOME")
        .map(Utf8PathBuf::from)
        .or_else(|| non_empty("HOME").map(|home| Utf8PathBuf::from(home).join(".local/share")))?;

    Some(data.join("signal-cli/attachments"))
}

/// The path of the file `signal-cli` saved as `id` in `dir`, or `None` when
/// `id` is not a single file name.
///
/// `signal-cli` names a file after the attachment's server ID, followed by the
/// sent file's extension as it was sent, which can hold spaces and any other
/// character.
/// An `id` that is empty, starts with `.`, or holds a path separator or NUL is
/// refused, so a path never leaves `dir`.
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

/// Every file `signal-cli` saves in `dir` for the data message `data`: its
/// attachments, link preview images, thumbnails of quoted attachments, and
/// avatars of shared contacts.
///
/// Each may also have a [`preview`] beside it.
/// An `id` that [`path`] refuses is left out.
#[must_use]
pub fn saved_files(data: &Value, dir: &Utf8Path) -> Vec<Utf8PathBuf> {
    SAVED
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

/// The preview `signal-cli` may save beside `file`: `<file>.preview`.
#[must_use]
pub fn preview(file: &Utf8Path) -> Utf8PathBuf {
    Utf8PathBuf::from(format!("{file}.preview"))
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
