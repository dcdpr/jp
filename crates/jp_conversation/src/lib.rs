//! Conversation-specific types and utilities.

#![warn(
    clippy::all,
    clippy::allow_attributes,
    clippy::cargo,
    clippy::missing_docs_in_private_items,
    clippy::nursery,
    clippy::pedantic,
    clippy::renamed_function_params,
    clippy::tests_outside_test_module,
    clippy::todo,
    clippy::try_err,
    clippy::unimplemented,
    clippy::unneeded_field_pattern,
    clippy::unseparated_literal_suffix,
    clippy::unused_result_ok,
    clippy::unused_trait_names,
    clippy::use_debug,
    clippy::unwrap_used,
    missing_docs,
    rustdoc::all,
    unused_doc_comments
)]
#![allow(
    rustdoc::private_intra_doc_links,
    reason = "we don't host the docs, and use them mainly for LSP integration"
)]

pub mod compaction;
mod compat;
pub mod conversation;
pub mod error;
pub mod event;
mod event_id;
#[cfg(any(test, feature = "fixtures"))]
mod fixtures;
pub mod patch;
pub mod position;
pub(crate) mod storage;
pub mod stream;
pub mod thread;

pub use compaction::{
    ByteSize, Compaction, CompactionRange, PolicySpec, RangeBound, ReasoningPolicy, SummaryOverlap,
    SummaryPolicy, SummarySource, ToolCallPolicy, resolve_range,
};
pub use conversation::{Conversation, ConversationId};
pub use error::Error;
pub use event::{ConversationEvent, EventKind};
pub use event_id::EventId;
pub use jp_label::Labels;
pub use patch::{EventOverlay, OverlayAction, OverlayMatcher, OverlayPatch};
pub use storage::{decode_event_value, rfc3339};
pub use stream::{ConversationStream, IterTurns, StreamError, Turn, TurnMut};

/// A wrapper around `DateTime<Utc>` that implements `Debug` to match `time`'s
/// `OffsetDateTime` format (e.g. `2020-01-01 0:00:00.0 +00`).
pub(crate) struct DebugDt<'a>(pub &'a chrono::DateTime<chrono::Utc>);

impl std::fmt::Debug for DebugDt<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use chrono::{Datelike as _, Timelike as _};
        let dt = self.0;
        let nanos = dt.nanosecond() % 1_000_000_000;
        write!(
            f,
            "{}-{:02}-{:02} {}:{:02}:{:02}",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
        )?;
        if nanos == 0 {
            write!(f, ".0")?;
        } else {
            let s = format!("{nanos:09}");
            write!(f, ".{}", s.trim_end_matches('0'))?;
        }
        write!(f, " +00")
    }
}

/// Format `DateTime<Utc>` like `time`'s human-readable serde: `"2023-01-01
/// 00:00:00.0"`.
fn fmt_dt(dt: &chrono::DateTime<chrono::Utc>) -> String {
    if dt.timestamp_subsec_nanos() == 0 {
        return dt.format("%Y-%m-%d %H:%M:%S.0").to_string();
    }
    dt.format("%Y-%m-%d %H:%M:%S.%9f")
        .to_string()
        .trim_end_matches('0')
        .to_owned()
}

/// Parse from `time`'s format or RFC 3339.
fn parse_dt(s: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
        .map(|dt| dt.and_utc())
        .or_else(|_| {
            chrono::DateTime::parse_from_rfc3339(s).map(|dt| dt.with_timezone(&chrono::Utc))
        })
        .map_err(|e| e.to_string())
}

/// Serialize a `DateTime<Utc>` in `time`'s human-readable format.
pub(crate) fn serialize_dt<S: serde::Serializer>(
    dt: &chrono::DateTime<chrono::Utc>,
    s: S,
) -> Result<S::Ok, S::Error> {
    s.serialize_str(&fmt_dt(dt))
}

/// Deserialize a `DateTime<Utc>` from `time`'s format or RFC 3339.
pub(crate) fn deserialize_dt<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<chrono::DateTime<chrono::Utc>, D::Error> {
    let s = <String as serde::Deserialize>::deserialize(d)?;
    parse_dt(&s).map_err(serde::de::Error::custom)
}

/// Serialize an optional `DateTime<Utc>` in `time`'s human-readable format.
#[expect(
    clippy::ref_option,
    reason = "serde serialize_with requires &Option<T>"
)]
pub(crate) fn serialize_dt_opt<S: serde::Serializer>(
    dt: &Option<chrono::DateTime<chrono::Utc>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match dt {
        Some(dt) => s.serialize_some(&fmt_dt(dt)),
        None => s.serialize_none(),
    }
}

/// Deserialize an optional `DateTime<Utc>` from `time`'s format or RFC 3339.
pub(crate) fn deserialize_dt_opt<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, D::Error> {
    let s: Option<String> = serde::Deserialize::deserialize(d)?;
    s.map_or_else(
        || Ok(None),
        |s| parse_dt(&s).map(Some).map_err(serde::de::Error::custom),
    )
}
