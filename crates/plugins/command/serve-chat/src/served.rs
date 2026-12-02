//! Which chats the bridge serves, and whether a received message is from one.
//!
//! [`Origin::of`] reads the chat a `signal-cli` `receive` envelope belongs to,
//! and [`Served::serves`] says whether that chat is served.
//! A group chat is served by its group ID, a direct chat by any of the sender's
//! account identifiers (account UUID or phone number).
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

/// The chat a received message belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A group chat, by its group ID.
    Group(String),

    /// A direct chat, by the sender's identifiers, as [`sender`] returns them.
    Direct(Vec<String>),
}

impl Origin {
    /// The chat of the `dataMessage` in `envelope`, or `None` when the envelope
    /// holds none (receipts, typing notices, sync messages).
    pub(crate) fn of(envelope: &Value) -> Option<Self> {
        let data = envelope.get("dataMessage")?;
        let group = data
            .pointer("/groupInfo/groupId")
            .and_then(Value::as_str)
            .filter(|group| !group.is_empty());

        Some(match group {
            Some(group) => Self::Group(group.to_owned()),
            None => Self::Direct(sender(envelope)),
        })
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
    let mut ids: Vec<String> = vec![];
    for name in ["sourceUuid", "sourceNumber", "source"] {
        let Some(id) = envelope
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
