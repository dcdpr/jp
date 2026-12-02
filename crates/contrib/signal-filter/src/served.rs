//! Chat allowlist matching for incoming `signal-cli` envelopes.
//!
//! [`EnvelopeMessage::extract`] extracts the data message and its
//! [`ChatOrigin`] from a `signal-cli` `receive` envelope.
//! [`ServedChats::serves`] checks whether that chat is in the allowlist: group
//! chats match by group ID, and direct chats match by any of the other party's
//! account identifiers (account UUID or phone number).
//!
//! This module performs no configuration parsing or logging; callers construct
//! [`ServedChats`] from configuration and handle dropped messages themselves.

use std::collections::BTreeSet;

use serde_json::Value;

/// Group IDs and account identifiers of the served chats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServedChats {
    groups: BTreeSet<String>,

    /// Account identifiers whose direct chats are served.
    accounts: BTreeSet<String>,
}

impl ServedChats {
    /// Create a [`ServedChats`] allowlist for the given `groups` and
    /// direct-chat `accounts`.
    pub fn new(
        groups: impl IntoIterator<Item = String>,
        accounts: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            groups: groups.into_iter().collect(),
            accounts: accounts.into_iter().collect(),
        }
    }

    /// Number of served chats.
    #[must_use]
    pub fn count(&self) -> usize {
        self.groups.len() + self.accounts.len()
    }

    /// Return whether `origin` is in the allowlist.
    ///
    /// A direct chat matches if any of its account identifiers is in
    /// `accounts`; a direct chat with no identifiers never matches.
    #[must_use]
    pub fn serves(&self, origin: &ChatOrigin) -> bool {
        match origin {
            ChatOrigin::Group(group) => self.serves_group(group),
            ChatOrigin::Direct(ids) => ids.iter().any(|id| self.serves_account(id)),
        }
    }

    /// Whether the group chat with ID `group` is served.
    #[must_use]
    pub fn serves_group(&self, group: &str) -> bool {
        self.groups.contains(group)
    }

    /// Whether the direct chat with the account identified by `account` is
    /// served.
    #[must_use]
    pub fn serves_account(&self, account: &str) -> bool {
        self.accounts.contains(account)
    }
}

/// A data message extracted from a `signal-cli` `receive` envelope, along with
/// its originating chat and envelope form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnvelopeMessage<'a> {
    /// The JSON `dataMessage` object containing text, attachments, and group
    /// metadata.
    pub data: &'a Value,

    pub origin: ChatOrigin,

    pub kind: EnvelopeKind,
}

/// Which envelope field carried the data message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnvelopeKind {
    /// `dataMessage`: a new message received by the account.
    Message,

    /// `editMessage.dataMessage`: an edit to an earlier message.
    Edit,

    /// `syncMessage.sentMessage`: a message (or edit) sent by this account from
    /// another linked device.
    Sent,
}

impl<'a> EnvelopeMessage<'a> {
    /// Extract the data message and its originating chat from `envelope`.
    ///
    /// Returns `None` if `envelope` carries no JSON-object data message (such
    /// as receipts, typing indicators, non-sent sync messages, or malformed
    /// non-object values) or if its `groupInfo` has no valid `groupId`.
    ///
    /// For messages sent from another linked device, the direct-chat origin is
    /// the destination account; for all other messages, it is the sender.
    pub(crate) fn extract(envelope: &'a Value) -> Option<Self> {
        let object = |path: &str| envelope.pointer(path).filter(|data| data.is_object());
        let (data, via, direct) = if let Some(data) = object("/dataMessage") {
            (data, EnvelopeKind::Message, sender(envelope))
        } else if let Some(data) = object("/editMessage/dataMessage") {
            (data, EnvelopeKind::Edit, sender(envelope))
        } else {
            let sent = object("/syncMessage/sentMessage")?;
            // A `sentMessage` transcript either embeds the `dataMessage` fields
            // directly or wraps an `editMessage`.
            let data = sent
                .pointer("/editMessage/dataMessage")
                .filter(|data| data.is_object())
                .unwrap_or(sent);
            (data, EnvelopeKind::Sent, destination(sent))
        };

        Some(Self {
            data,
            origin: ChatOrigin::from_data(data, direct)?,
            kind: via,
        })
    }
}

/// The chat that a received message belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatOrigin {
    /// A group chat, identified by its group ID.
    Group(String),

    /// A direct chat, identified by the other party's account identifiers
    /// (account UUID first, then phone number).
    Direct(Vec<String>),
}

impl ChatOrigin {
    /// Determine the chat origin from `data`'s `groupInfo`, falling back to a
    /// direct chat with `direct` when `groupInfo` is absent or null.
    ///
    /// Returns `None` if `groupInfo` is present without a non-empty `groupId`,
    /// so a malformed group message is never misclassified as a direct message.
    fn from_data(data: &Value, direct: Vec<String>) -> Option<Self> {
        match data.get("groupInfo") {
            None | Some(Value::Null) => Some(Self::Direct(direct)),
            Some(group) => group
                .get("groupId")
                .and_then(Value::as_str)
                .filter(|group| !group.is_empty())
                .map(|group| Self::Group(group.to_owned())),
        }
    }

    /// Return whether this is a group or a direct chat.
    #[must_use]
    pub fn kind(&self) -> ChatKind {
        match self {
            Self::Group(_) => ChatKind::Group,
            Self::Direct(_) => ChatKind::Direct,
        }
    }
}

/// Whether a chat is a group or a direct chat, without identifying details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatKind {
    Group,
    Direct,
}

impl ChatKind {
    /// Return `"group"` or `"direct"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Direct => "direct",
        }
    }
}

/// Deduplicated, non-empty sender identifiers from `envelope`: account UUID
/// first, then phone number.
#[must_use]
pub fn sender(envelope: &Value) -> Vec<String> {
    identifiers(envelope, ["sourceUuid", "sourceNumber", "source"])
}

/// Deduplicated, non-empty destination identifiers from a `sentMessage`
/// transcript: account UUID first, then phone number.
fn destination(sent: &Value) -> Vec<String> {
    identifiers(sent, [
        "destinationUuid",
        "destinationNumber",
        "destination",
    ])
}

/// The deduplicated, non-empty string values of the fields `names` in `value`,
/// in that order.
fn identifiers(value: &Value, names: [&str; 3]) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    for name in names {
        let Some(id) = value
            .get(name)
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }

    ids
}

#[cfg(test)]
#[path = "served_tests.rs"]
mod tests;
