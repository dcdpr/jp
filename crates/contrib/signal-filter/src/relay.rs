//! What the `signal-filter` binary does with each line `signal-cli` writes.
//!
//! Requests going the other way are checked by [`crate::request::check`].

use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;

use crate::{
    attachments::{preview, saved_files},
    received::{Received, classify},
    served::{ChatKind, ServedChats},
};

/// What to do with a line `signal-cli` wrote on stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromSignal {
    /// Pass the line on unchanged: a response, or a message from a served chat.
    Pass,

    /// Drop the line and say nothing: anything that is neither a response nor a
    /// message, including lines that are not JSON.
    Drop,

    /// Drop a message from a chat that is not served, and remove the files
    /// `signal-cli` may have saved for it, previews included.
    Unserved {
        kind: ChatKind,
        files: Vec<Utf8PathBuf>,
    },
}

/// Decide what to do with `line`, for a reader serving `served` whose
/// `signal-cli` saves attachments in `attachments`.
#[must_use]
pub fn from_signal(line: &str, served: &ServedChats, attachments: &Utf8Path) -> FromSignal {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return FromSignal::Drop;
    };

    match classify(&message, served) {
        Received::Response | Received::Served { .. } => FromSignal::Pass,
        Received::Unserved { data, kind } => FromSignal::Unserved {
            kind,
            files: saved_files(data, attachments)
                .into_iter()
                .flat_map(|file| {
                    let preview = preview(&file);
                    [file, preview]
                })
                .collect(),
        },
        Received::Other => FromSignal::Drop,
    }
}

/// A line for the log saying a message from an unserved chat of `kind` was
/// dropped.
#[must_use]
pub fn dropped_note(kind: ChatKind) -> String {
    format!(
        "signal-filter: dropped a message from an unserved {} chat",
        kind.as_str()
    )
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
