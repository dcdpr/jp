//! Classifies JSON-RPC messages written to stdout by `signal-cli`.

use serde_json::Value;

use crate::served::{ChatKind, ChatOrigin, EnvelopeKind, EnvelopeMessage, ServedChats};

/// Classification of a JSON-RPC message from `signal-cli` against a
/// [`ServedChats`] set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received<'a> {
    /// A JSON-RPC response (`id` with `result` or `error`, and no `method`).
    Response,

    /// An incoming `dataMessage` from a served chat.
    Served {
        envelope: &'a Value,
        data: &'a Value,
        origin: ChatOrigin,
    },

    /// A message, edit, or sent-message sync from an unserved chat.
    ///
    /// `data` is the data message object containing any saved attachment
    /// references.
    Unserved { data: &'a Value, kind: ChatKind },

    /// Any other notification: receipts, typing indicators, other sync
    /// messages, edits or sent-message syncs in served chats, and unrecognized
    /// notifications.
    Other,
}

/// Classifies a parsed JSON-RPC message from `signal-cli` against `served`.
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

/// Extracts the envelope object from a `receive` notification, or `None` if
/// `message` is not a `receive` notification.
///
/// `signal-cli` places the envelope at `params.envelope` in automatic receive
/// mode and at `params.result.envelope` for `subscribeReceive` subscriptions.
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
