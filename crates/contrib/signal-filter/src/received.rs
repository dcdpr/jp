//! What a line `signal-cli` writes on stdout is, to a reader serving some
//! chats.

use serde_json::Value;

use crate::served::{ChatKind, ChatOrigin, EnvelopeKind, EnvelopeMessage, ServedChats};

/// What a JSON-RPC message from `signal-cli` is, given the served chats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received<'a> {
    /// The answer to a request: an `id` with a `result` or an `error`, and no
    /// `method`.
    Response,

    /// A new message someone sent to the account, its envelope's `dataMessage`,
    /// from a served chat.
    Served {
        envelope: &'a Value,
        data: &'a Value,
        origin: ChatOrigin,
    },

    /// A message from a chat that is not served: a new message, an edit, or a
    /// message the account sent from another of its devices.
    ///
    /// `data` is the data message, which names the files `signal-cli` saved.
    Unserved { data: &'a Value, kind: ChatKind },

    /// Any other notification: receipts, typing notices, sync messages, edits
    /// and messages sent from another device in a served chat, and kinds this
    /// crate does not know.
    Other,
}

/// Sort `message`, one parsed line of `signal-cli` stdout, by what it is and,
/// for a message, whether `served` serves its chat.
#[must_use]
pub fn classify<'a>(message: &'a Value, served: &ServedChats) -> Received<'a> {
    if is_response(message) {
        return Received::Response;
    }
    let Some(envelope) = envelope(message) else {
        return Received::Other;
    };
    let Some(EnvelopeMessage { data, origin, kind }) = EnvelopeMessage::extract(envelope) else {
        return Received::Other;
    };

    if !served.serves(&origin) {
        return Received::Unserved {
            data,
            kind: origin.kind(),
        };
    }
    if kind != EnvelopeKind::Message {
        return Received::Other;
    }

    Received::Served {
        envelope,
        data,
        origin,
    }
}

/// The envelope of a `receive` notification, or `None` when `message` is not
/// one.
///
/// `signal-cli` puts it at `params.envelope` when it receives on start, and at
/// `params.result.envelope` for a `subscribeReceive` subscription.
#[must_use]
pub fn envelope(message: &Value) -> Option<&Value> {
    if message.get("method").and_then(Value::as_str) != Some("receive") {
        return None;
    }
    let params = message.get("params")?;

    params
        .get("envelope")
        .or_else(|| params.pointer("/result/envelope"))
}

fn is_response(message: &Value) -> bool {
    message.get("method").is_none()
        && message.get("id").is_some()
        && (message.get("result").is_some() || message.get("error").is_some())
}

#[cfg(test)]
#[path = "received_tests.rs"]
mod tests;
