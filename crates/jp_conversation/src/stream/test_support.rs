//! Building and checking streams entry by entry, for the stream's tests.

use crate::{
    EventId,
    stream::{
        ConversationStream,
        entry::{InternalEvent, StoredEvent},
    },
};

impl ConversationStream {
    /// Append entries carrying known IDs.
    ///
    /// IDs are normally assigned by the stream, so a test that needs to name
    /// one builds the entries itself.
    /// Going through here registers those IDs, which is what the uniqueness
    /// invariant on `event_ids` needs; pushing onto `events` directly would
    /// leave the stream able to hand out an ID it already holds.
    pub(super) fn extend_entries(&mut self, entries: impl IntoIterator<Item = InternalEvent>) {
        for entry in entries {
            self.adopt(entry);
        }
    }

    /// Return whether `event_ids` contains the [`EventId`] of every entry in
    /// the stream.
    ///
    /// Tests the `event_ids` invariant directly rather than checking for ID
    /// collisions, since random IDs rarely collide even if `event_ids` falls
    /// out of sync.
    pub(super) fn id_set_covers_entries(&self) -> bool {
        self.events
            .iter()
            .all(|entry| self.event_ids.contains(&entry.event_id))
    }
}

impl StoredEvent {
    /// Convert a [`StoredEvent`] into an [`InternalEvent`], generating a random
    /// [`EventId`] if none is set.
    ///
    /// Used by single-entry storage round-trip tests where no
    /// [`ConversationStream`] is present to assign or deduplicate IDs.
    pub(super) fn into_entry(self) -> InternalEvent {
        InternalEvent {
            event_id: self.event_id.unwrap_or_else(EventId::random),
            payload: self.payload,
        }
    }
}
