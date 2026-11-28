//! The storage boundary: turning a stream into stored JSON and back.
//!
//! [`ConversationStream::from_parts`] and [`ConversationStream::to_parts`] are
//! the entry points.

use std::{collections::HashSet, sync::Arc};

use chrono::Utc;
use jp_config::{AppConfig, FillDefaults as _, PartialAppConfig, PartialConfig as _};
use serde::de::Error as _;
use serde_json::Value;
use tracing::warn;

use crate::{
    EventId,
    event::ConversationEvent,
    event_id::EventIds,
    stream::{
        ConversationStream, StreamError, config_delta,
        entry::{EventPayload, InternalEvent, StoredEvent},
    },
};

/// The storage boundary: turning a stream into stored JSON and back.
///
/// This is where a file's shortcomings are dealt with — a legacy layout, an
/// entry with no ID, two entries sharing one.
/// A stream reaching the rest of JP has none of them, so the stream's other
/// methods can assume its invariants instead of checking them.
impl ConversationStream {
    /// Construct a stream from a base config and serialized events.
    ///
    /// Duplicate entry IDs are repaired on later occurrences, with a warning
    /// for each replacement.
    /// Payloads and timestamps are preserved.
    ///
    /// The storage layer reads `base_config.json` as a raw JSON [`Value`] and
    /// `events.json` as raw JSON values.
    /// All deserialization, including schema-aware stripping of unknown fields
    /// from the base config, stays inside `jp_conversation`.
    ///
    /// `fallback` supplies values for fields the stored config cannot provide,
    /// and is read only when the stored config on its own cannot be finalized.
    /// Pass [`PartialAppConfig::empty()`] to hold the stored config to standing
    /// alone.
    ///
    /// The returned stream has `created_at` set to [`Utc::now()`].
    /// The caller should chain [`.with_created_at()`] to set the correct
    /// creation time from the conversation ID.
    ///
    /// # Errors
    ///
    /// Returns an error if event deserialization fails, or if the config cannot
    /// be finalized even after `fallback` is applied.
    ///
    /// [`.with_created_at()`]: Self::with_created_at
    pub fn from_parts(
        base_config: Value,
        events: Vec<Value>,
        fallback: &PartialAppConfig,
    ) -> Result<Self, StreamError> {
        let base_config = crate::compat::deserialize_partial_config(base_config);

        let stored = events
            .into_iter()
            .map(|v| serde_json::from_value::<StoredEvent>(v).map_err(StreamError::Json))
            .collect::<Result<Vec<_>, _>>()?;

        let mut event_ids = EventIds::default();
        // Every ID the file carries is reserved before any entry is settled, so
        // a generated replacement cannot take one belonging to an entry further
        // down the file.
        event_ids.reserve(stored.iter().filter_map(|e| e.event_id.clone()));

        let mut seen = HashSet::with_capacity(stored.len());
        let mut duplicated_event_ids = HashSet::new();
        let events = stored
            .into_iter()
            .map(|StoredEvent { event_id, payload }| {
                let event_id = match event_id {
                    // A legacy entry has no identity yet; give it one.
                    None => event_ids.fresh(),
                    // The first entry to carry an ID keeps it.
                    Some(id) if seen.insert(id.clone()) => id,
                    // A later one cannot, so it is reassigned and the shared
                    // value recorded: repair restores uniqueness, but it cannot
                    // say which entry a reference to that value meant.
                    Some(id) => {
                        let replacement = event_ids.fresh();
                        warn!(
                            event_id = %id,
                            replacement_event_id = %replacement,
                            "Regenerated duplicate conversation event ID.",
                        );
                        duplicated_event_ids.insert(id);
                        replacement
                    }
                };

                InternalEvent { event_id, payload }
            })
            .collect();

        Ok(Self {
            base_config: finalize_recovered_config(base_config, fallback)?,
            events,
            event_ids,
            duplicated_event_ids,
            created_at: Utc::now(),
        })
    }

    /// Deserialize the [`ConversationEvent`]s from a stored `events.json` array
    /// without building a [`ConversationStream`] or resolving its config.
    ///
    /// Skips `config_delta` (including the leading base-config entry in legacy
    /// streams), `compaction`, and `event_overlay` entries without parsing
    /// them, as well as unrecognized event kinds and unknown `ChatResponse`
    /// variants.
    /// Entry `event_id`s are ignored.
    ///
    /// # Errors
    ///
    /// Returns an error if an entry is not a JSON object or if a known
    /// conversation event fails to deserialize.
    pub fn events_from_parts(events: Vec<Value>) -> Result<Vec<ConversationEvent>, StreamError> {
        let mut out = Vec::with_capacity(events.len());
        for mut value in events {
            let Some(object) = value.as_object_mut() else {
                return Err(StreamError::Json(serde_json::Error::custom(
                    "stream entry must be a JSON object",
                )));
            };
            object.shift_remove("event_id");

            if let Some(event) = EventPayload::event_from_value(value).map_err(StreamError::Json)? {
                out.push(event);
            }
        }

        Ok(out)
    }

    /// The IDs this load found on more than one entry.
    ///
    /// Repair kept the first entry carrying such an ID and reassigned the rest,
    /// which restores uniqueness but cannot say which entry a pre-existing
    /// reference to the shared ID meant.
    /// A feature that resolves references treats a reference to one of these as
    /// unresolved, and must do so within this load cycle: once the repaired
    /// stream is saved the file holds unique IDs, and a later load reports
    /// nothing here.
    ///
    /// Scoped to this stream's own load.
    /// Entries taken from another stream, through [`Self::append_stream`] or
    /// [`Extend`], arrive without that stream's record, so a consumer resolving
    /// a reference against a copy asks the stream that read the file.
    #[must_use]
    pub const fn duplicated_event_ids(&self) -> &HashSet<EventId> {
        &self.duplicated_event_ids
    }

    /// Decompose the stream into its storable parts.
    ///
    /// Returns the base config and the serialized events array as raw JSON.
    /// The storage layer writes these to `base_config.json` and `events.json`
    /// respectively.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails.
    pub fn to_parts(&self) -> Result<(Value, Vec<Value>), StreamError> {
        let base_config =
            serde_json::to_value(self.base_config.to_partial()).map_err(StreamError::Json)?;

        let events = self
            .events
            .iter()
            .map(|e| serde_json::to_value(e).map_err(StreamError::Json))
            .collect::<Result<_, _>>()?;

        Ok((base_config, events))
    }

    /// Construct a stream from the legacy on-disk format where the base config
    /// was packed as the first element in the events array.
    ///
    /// Used by the storage layer's backward-compatibility migration path.
    /// If the first element is not a `ConfigDelta`, returns `None`.
    ///
    /// The returned stream has `created_at` set to [`Utc::now()`].
    /// The caller should chain [`.with_created_at()`] to set the correct
    /// creation time from the conversation ID.
    ///
    /// # Errors
    ///
    /// Returns an error if event deserialization or config conversion fails.
    ///
    /// [`.with_created_at()`]: Self::with_created_at
    pub fn from_legacy_events(
        events: Vec<Value>,
        fallback: &PartialAppConfig,
    ) -> Result<Option<Self>, StreamError> {
        if events.is_empty() {
            return Ok(None);
        }

        // Peek at the first element's type tag.
        let tag = events[0]
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();

        if tag != "config_delta" {
            return Ok(None);
        }

        // Extract the config subtree as the base config value.
        let base_config = config_delta::subtree(&events[0]);

        // Remaining elements are events. from_parts handles compat stripping.
        let events = events.into_iter().skip(1).collect();

        Ok(Some(Self::from_parts(base_config, events, fallback)?))
    }
}

/// Finalize a recovered stored config, repairing it from `fallback` only if
/// what was stored cannot stand on its own.
///
/// A conversation's config is complete by construction: it is written from a
/// resolved [`AppConfig`], and it overrides the workspace rather than
/// inheriting from it.
/// Recovering an unreadable stored config can break that, because a field
/// required to finalize may be among the ones dropped, and the value replacing
/// it has to come from somewhere.
/// `fallback` is that somewhere, read only on the path where the alternative is
/// a conversation that will not load at all.
fn finalize_recovered_config(
    partial: PartialAppConfig,
    fallback: &PartialAppConfig,
) -> Result<Arc<AppConfig>, StreamError> {
    if fallback.is_empty() {
        return Ok(jp_config::util::build(partial)?.into());
    }

    let error = match jp_config::util::build(partial.clone()) {
        Ok(config) => return Ok(config.into()),
        Err(error) => error,
    };

    warn!(
        %error,
        "Stored conversation config cannot be finalized; filling the gap from the workspace \
         config. The filled value is written back the next time the conversation is saved.",
    );

    Ok(jp_config::util::build(partial.fill_from(fallback.clone()))?.into())
}
