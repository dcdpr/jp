//! Line-level filtering decisions for `signal-cli` stdout.
//!
//! Outbound requests are validated by [`crate::request::check`].

use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;

use crate::{
    attachments::saved_files,
    received::{Received, classify},
    served::{ChatKind, ServedChats},
};

/// Action to take on a line received from `signal-cli`'s stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundAction {
    /// Forward the line unchanged (a JSON-RPC response or a message from a
    /// served chat).
    Pass,

    /// Drop the line silently (non-JSON lines and notifications other than
    /// unserved messages).
    Drop,

    /// Drop a message from an unserved chat and remove its saved attachments
    /// along with any paired [`preview`] files.
    ///
    /// [`preview`]: crate::attachments::preview
    Unserved {
        kind: ChatKind,
        files: Vec<Utf8PathBuf>,
    },
}

/// Decides how to handle a raw `line` from `signal-cli` given the `served`
/// chats and `attachments` directory.
#[must_use]
pub fn from_signal(line: &str, served: &ServedChats, attachments: &Utf8Path) -> InboundAction {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return InboundAction::Drop;
    };

    match classify(&message, served) {
        Received::Response | Received::Served { .. } => InboundAction::Pass,
        Received::Unserved { data, kind } => InboundAction::Unserved {
            kind,
            files: saved_files(data, attachments),
        },
        Received::Other => InboundAction::Drop,
    }
}

/// Formats the stderr log line for a dropped message from an unserved chat of
/// `kind`.
#[must_use]
pub fn dropped_log_line(kind: ChatKind) -> String {
    format!(
        "signal-filter: dropped a message from an unserved {} chat",
        kind.as_str()
    )
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
