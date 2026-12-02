//! Which chats the bridge serves, and whether a received message is from one.
//!
//! [`Carried::of`] finds the data message a `signal-cli` `receive` envelope
//! carries and the chat it belongs to, and [`Served::serves`] says whether that
//! chat is served.
//! A group chat is served by its group ID, a direct chat by any of the other
//! person's account identifiers (account UUID or phone number).
//!
//! The module reads no configuration and logs nothing: the caller resolves the
//! served set from its own configuration and decides what a verdict means.

use std::collections::BTreeSet;

use serde_json::Value;

/// The chats the bridge serves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Served {
    groups: BTreeSet<String>,

    /// Account identifiers whose direct chats are served.
    accounts: BTreeSet<String>,
}

impl Served {
    /// Serve the group chats in `groups` and the direct chats with the accounts
    /// in `accounts`.
    pub(crate) fn new(
        groups: impl IntoIterator<Item = String>,
        accounts: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            groups: groups.into_iter().collect(),
            accounts: accounts.into_iter().collect(),
        }
    }

    /// Number of served chats.
    pub(crate) fn count(&self) -> usize {
        self.groups.len() + self.accounts.len()
    }

    /// Whether messages from `origin` are served.
    ///
    /// A direct chat is served when any of the sender's identifiers is; a
    /// sender with no identifiers is never served.
    pub(crate) fn serves(&self, origin: &Origin) -> bool {
        match origin {
            Origin::Group(group) => self.groups.contains(group),
            Origin::Direct(sender) => sender.iter().any(|id| self.accounts.contains(id)),
        }
    }
}

/// A data message a `receive` envelope carries, and the chat it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Carried<'a> {
    /// The data message: its text, attachments, and group.
    pub data: &'a Value,

    pub origin: Origin,

    pub via: Via,
}

/// Where in an envelope a data message sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// `dataMessage`: a message someone sent to the account.
    Message,

    /// `editMessage.dataMessage`: a new version of an earlier message.
    Edit,

    /// `syncMessage.sentMessage`: a message the account sent from another of
    /// its devices, or that message's edit.
    Sent,
}

impl<'a> Carried<'a> {
    /// The data message in `envelope` and its chat, or `None` when the envelope
    /// carries none (receipts, typing notices, other sync messages) or its
    /// group metadata names no group.
    ///
    /// The chat of a message sent from another device is its destination; any
    /// other message's chat is its sender's.
    pub(crate) fn of(envelope: &'a Value) -> Option<Self> {
        let (data, via, direct) = if let Some(data) = envelope.get("dataMessage") {
            (data, Via::Message, sender(envelope))
        } else if let Some(data) = envelope.pointer("/editMessage/dataMessage") {
            (data, Via::Edit, sender(envelope))
        } else {
            let sent = envelope.pointer("/syncMessage/sentMessage")?;
            // The transcript holds the data message's fields, or its edit.
            let data = sent.pointer("/editMessage/dataMessage").unwrap_or(sent);
            (data, Via::Sent, destination(sent))
        };

        Some(Self {
            data,
            origin: Origin::of(data, direct)?,
            via,
        })
    }
}

/// The chat a received message belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A group chat, by its group ID.
    Group(String),

    /// A direct chat, by the other person's identifiers, account UUID first.
    Direct(Vec<String>),
}

impl Origin {
    /// The chat of `data`: its group, or the direct chat with the account
    /// `direct` identifies when it has no group metadata.
    ///
    /// Returns `None` when `data` has group metadata without a group ID, so a
    /// malformed group message is never taken for a direct one.
    fn of(data: &Value, direct: Vec<String>) -> Option<Self> {
        match data.get("groupInfo") {
            None | Some(Value::Null) => Some(Self::Direct(direct)),
            Some(group) => group
                .get("groupId")
                .and_then(Value::as_str)
                .filter(|group| !group.is_empty())
                .map(|group| Self::Group(group.to_owned())),
        }
    }

    /// Whether this is a group or a direct chat.
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Group(_) => Kind::Group,
            Self::Direct(_) => Kind::Direct,
        }
    }
}

/// Whether a chat is a group or a direct chat, without identifying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Group,
    Direct,
}

impl Kind {
    /// `group` or `direct`.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Direct => "direct",
        }
    }
}

/// Deduplicated, non-empty sender identifiers from `envelope`: account UUID
/// first, then phone number.
pub(crate) fn sender(envelope: &Value) -> Vec<String> {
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
