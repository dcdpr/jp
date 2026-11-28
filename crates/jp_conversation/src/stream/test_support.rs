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

    /// Whether `event_ids` still holds every ID the stream's entries carry.
    ///
    /// The invariant that field documents, checked directly.
    /// Watching for a reused ID would not: two generated IDs practically never
    /// collide, so the check would hold whether or not the set was in step.
    pub(super) fn id_set_covers_entries(&self) -> bool {
        self.events
            .iter()
            .all(|entry| self.event_ids.contains(&entry.event_id))
    }
}

impl StoredEvent {
    /// Settle this entry's identity on its own, outside a stream.
    ///
    /// A test asserting on one entry's storage round-trip has no stream to take
    /// an ID from, and reading a single entry cannot check uniqueness against
    /// entries it never saw.
    /// Loading a stream goes through `ConversationStream::from_parts`, which
    /// settles every entry's ID together.
    pub(super) fn into_entry(self) -> InternalEvent {
        InternalEvent {
            event_id: self.event_id.unwrap_or_else(EventId::random),
            payload: self.payload,
        }
    }
}
