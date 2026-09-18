//! Defines the Conversation structure.

use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use jp_id::{
    Id, NANOSECONDS_PER_DECISECOND,
    parts::{TargetId, Variant},
};
use jp_label::Labels;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A sequence of events between the user and LLM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// The optional title of the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// The last time the conversation was activated.
    #[serde(
        serialize_with = "crate::serialize_dt",
        deserialize_with = "crate::deserialize_dt"
    )]
    pub last_activated_at: DateTime<Utc>,

    /// When the conversation was pinned, or `None` if not pinned.
    ///
    /// Pinned conversations are displayed prominently in listings and pickers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_dt_opt",
        deserialize_with = "crate::deserialize_dt_opt"
    )]
    pub pinned_at: Option<DateTime<Utc>>,

    /// When the conversation was archived, or `None` if not archived.
    ///
    /// Set when the conversation is moved to the archive partition, cleared
    /// when unarchived.
    /// Used for sorting archived conversation listings.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_dt_opt",
        deserialize_with = "crate::deserialize_dt_opt"
    )]
    pub archived_at: Option<DateTime<Utc>>,

    /// When the conversation expires.
    ///
    /// An expired conversation that is not active, may be garbage collected by
    /// the system.
    ///
    /// The expiration timestamp is the *earliest* time at which the
    /// conversation will be garbage collected.
    /// In other words, if the timestamp is in the future, garbage collection
    /// will not occur, if the timestamp is *exactly* now, the conversation
    /// *might* be garbage collected, but it might also happen at a later time,
    /// when the timestamp is in the past.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_dt_opt",
        deserialize_with = "crate::deserialize_dt_opt"
    )]
    pub expires_at: Option<DateTime<Utc>>,

    /// Key-value annotations attached to the conversation.
    ///
    /// Labels are set from the CLI (`--label`) or produced from the
    /// `conversation.labels` config rules, and are used to find conversations
    /// by the context they were created in.
    /// Keys match `[A-Za-z0-9_-]+`; a key holds a set of values, and a bare
    /// label is stored as the empty value.
    #[serde(default, skip_serializing_if = "Labels::is_empty")]
    pub labels: Labels,

    /// The time of the last event, or `None` if the conversation is empty.
    #[serde(skip)]
    pub last_event_at: Option<DateTime<Utc>>,

    /// The number of events in the conversation.
    #[serde(skip)]
    pub events_count: usize,
}

impl Default for Conversation {
    fn default() -> Self {
        Self {
            last_activated_at: Utc::now(),
            title: None,
            pinned_at: None,
            archived_at: None,
            expires_at: None,
            labels: Labels::default(),
            last_event_at: None,
            events_count: 0,
        }
    }
}

impl Conversation {
    /// Creates a new conversation with the given title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: Some(title.into()),
            ..Default::default()
        }
    }

    /// Sets whether the conversation is ephemeral.
    #[must_use]
    pub const fn with_ephemeral(mut self, ephemeral: Option<DateTime<Utc>>) -> Self {
        self.expires_at = ephemeral;
        self
    }

    /// Sets the last activated at timestamp.
    #[must_use]
    pub const fn with_last_activated_at(mut self, last_activated_at: DateTime<Utc>) -> Self {
        self.last_activated_at = last_activated_at;
        self
    }

    /// Returns whether the conversation is pinned.
    #[must_use]
    pub const fn is_pinned(&self) -> bool {
        self.pinned_at.is_some()
    }
}

/// How many characters of a conversation title reach its directory name.
const TITLE_SLUG_CHARS: usize = 60;

/// ID wrapper for Conversation
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConversationId(#[serde(with = "jp_id::serde")] DateTime<Utc>);

impl fmt::Debug for ConversationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ConversationId")
            .field(&self.as_deciseconds())
            .finish()
    }
}

impl ConversationId {
    /// Get the timestamp of the conversation id.
    #[must_use]
    pub const fn timestamp(&self) -> DateTime<Utc> {
        self.0
    }

    /// Get the timestamp of the conversation id as deciseconds.
    ///
    /// # Panics
    ///
    /// Panics if the timestamp is out of range for nanosecond conversion.
    #[must_use]
    pub fn as_deciseconds(&self) -> i64 {
        self.timestamp()
            .timestamp_nanos_opt()
            .expect("timestamp in range")
            / i64::from(NANOSECONDS_PER_DECISECOND)
    }

    /// Try to create a conversation id from deciseconds.
    ///
    /// # Errors
    ///
    /// Returns an error if the deciseconds cannot be converted to a valid UTC
    /// timestamp.
    pub fn try_from_deciseconds(deciseconds: i64) -> Result<Self> {
        let nanos = deciseconds
            .checked_mul(i64::from(NANOSECONDS_PER_DECISECOND))
            .ok_or_else(|| {
                jp_id::Error::InvalidTimestamp("decisecond timestamp overflow".to_owned())
            })?;
        let timestamp = DateTime::from_timestamp_nanos(nanos);

        Ok(Self(timestamp))
    }

    /// Try to create a conversation id from a string of deciseconds.
    ///
    /// # Errors
    ///
    /// Returns an error if the deciseconds cannot be parsed or converted to a
    /// valid UTC timestamp.
    pub fn try_from_deciseconds_str(deciseconds: impl AsRef<str>) -> Result<Self> {
        let deciseconds = deciseconds.as_ref().parse::<i64>().map_err(|_| {
            Error::InvalidIdFormat(format!("Invalid deciseconds: {}", deciseconds.as_ref()))
        })?;

        Self::try_from_deciseconds(deciseconds)
    }

    /// Create a conversation id from a directory name.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory name is missing the target ID or
    /// timestamp.
    pub fn try_from_dirname(dirname: impl AsRef<str>) -> Result<Self> {
        dirname
            .as_ref()
            .split('-')
            .next()
            .ok_or_else(|| jp_id::Error::MissingTargetId.into())
            .and_then(Self::try_from_deciseconds_str)
    }

    /// Create a directory name from the conversation id.
    ///
    /// The title contributes a slug of at most [`TITLE_SLUG_CHARS`] characters,
    /// lowercased, with everything non-alphanumeric replaced by `-`.
    /// A title too long for that loses the word the cut landed in the middle
    /// of.
    /// An absent, empty, or wholly non-alphanumeric title leaves the timestamp
    /// alone.
    #[must_use]
    pub fn to_dirname(&self, title: Option<&str>) -> String {
        let source = title.unwrap_or_default().trim();
        // Characters, not bytes: `take` counts characters, so measuring the
        // title in bytes reports a title in a multi-byte script as over-long
        // while nothing was actually cut.
        let truncated = source.chars().count() > TITLE_SLUG_CHARS;
        let slug = source
            .chars()
            .take(TITLE_SLUG_CHARS)
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_end_matches('-')
            .to_lowercase();

        let ts = self.as_deciseconds().to_string();
        if slug.is_empty() {
            return ts;
        }

        let mut dirname = format!("{ts}-{slug}");
        // The separator between the timestamp and the slug sits at `ts.len()`,
        // so requiring a later one keeps a slug with no word break of its own
        // from being dropped in full.
        if truncated
            && let Some(i) = dirname.rfind('-')
            && i > ts.len()
        {
            dirname.truncate(i);
        }

        dirname
    }
}

impl TryFrom<DateTime<Utc>> for ConversationId {
    type Error = Error;

    fn try_from(timestamp: DateTime<Utc>) -> Result<Self> {
        use chrono::Timelike as _;

        let nanos = timestamp.nanosecond();
        let truncated_nanos = (nanos / NANOSECONDS_PER_DECISECOND) * NANOSECONDS_PER_DECISECOND;

        timestamp
            .with_nanosecond(truncated_nanos)
            .ok_or_else(|| {
                jp_id::Error::InvalidTimestamp("invalid nanosecond value".to_owned()).into()
            })
            .map(Self)
    }
}

impl Id for ConversationId {
    fn variant() -> Variant {
        'c'.into()
    }

    fn target_id(&self) -> TargetId {
        self.as_deciseconds().to_string().into()
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.format_id(f)
    }
}

impl FromStr for ConversationId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        jp_id::parse::<Self>(s)
            .map(|p| p.target_id)
            .map_err(Into::into)
            .and_then(Self::try_from_deciseconds_str)
    }
}

impl Default for ConversationId {
    fn default() -> Self {
        Self::try_from(Utc::now()).expect("valid timestamp")
    }
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
