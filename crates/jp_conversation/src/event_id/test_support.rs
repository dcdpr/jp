//! Inspecting an ID set from other modules' tests.

use crate::{EventId, event_id::EventIds};

impl EventIds {
    /// Whether this set has handed out `id`.
    pub(crate) fn contains(&self, id: &EventId) -> bool {
        self.0.contains(id)
    }
}
