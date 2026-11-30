//! Repairing the structural invariants that filtering a stream can break.
//!
//! [`ConversationStream::sanitize`] is the entry point; the steps it runs are
//! private to this module.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::{
    event::{ConversationEvent, EventKind, InquiryId, ToolCallResponse, TurnStart},
    stream::{
        ConversationStream,
        entry::{EventPayload, InternalEvent},
    },
};

impl ConversationStream {
    /// Repairs structural invariants that may be violated after arbitrary
    /// filtering.
    ///
    /// Specifically:
    ///
    /// 1. Drops conversation events before the first [`ChatRequest`],
    ///    preserving [`ConfigDelta`]s and [`TurnStart`]s.
    /// 2. Removes orphaned [`ToolCallResponse`]s whose matching
    ///    [`ToolCallRequest`] is missing.
    /// 3. Injects synthetic error [`ToolCallResponse`]s for
    ///    [`ToolCallRequest`]s that lack a matching response.
    /// 4. Removes orphaned [`InquiryResponse`]s whose matching
    ///    [`InquiryRequest`] is missing.
    /// 5. Removes orphaned [`InquiryRequest`]s whose matching
    ///    [`InquiryResponse`] is missing.
    /// 6. Removes a trailing [`TurnStart`] with no following events (artifact
    ///    of an interrupted turn).
    /// 7. Normalizes [`TurnStart`] events: ensures the stream begins with
    ///    exactly one `TurnStart` and re-indexes all turn starts to a
    ///    zero-based sequence.
    ///
    /// [`ChatRequest`]: crate::event::ChatRequest
    /// [`ConfigDelta`]: crate::stream::ConfigDelta
    /// [`InquiryRequest`]: crate::event::InquiryRequest
    /// [`InquiryResponse`]: crate::event::InquiryResponse
    /// [`ToolCallRequest`]: crate::event::ToolCallRequest
    /// [`ToolCallResponse`]: crate::event::ToolCallResponse
    /// [`TurnStart`]: crate::event::TurnStart
    pub fn sanitize(&mut self) {
        self.drop_leading_non_user_events();
        self.remove_orphaned_tool_call_responses();
        self.sanitize_orphaned_tool_calls();
        self.remove_orphaned_inquiry_responses();
        self.remove_orphaned_inquiry_requests();
        self.trim_trailing_empty_turn();
        self.normalize_turn_starts();
    }

    /// Drops conversation events before the first [`ChatRequest`] that would be
    /// invalid as leading content (e.g. assistant responses, tool call
    /// results).
    /// [`ConfigDelta`]s and [`TurnStart`]s are preserved — config deltas
    /// maintain configuration state, and turn markers are invisible to
    /// providers but useful for `--last`.
    ///
    /// [`ChatRequest`]: crate::event::ChatRequest
    /// [`ConfigDelta`]: crate::stream::ConfigDelta
    fn drop_leading_non_user_events(&mut self) {
        let Some(pos) = self.events.iter().position(
            |e| matches!(&e.payload, EventPayload::Event(event) if event.is_chat_request()),
        ) else {
            return;
        };

        let mut idx = 0;
        self.events.retain(|event| {
            let i = idx;
            idx += 1;
            if i >= pos {
                return true;
            }
            match &event.payload {
                EventPayload::ConfigDelta(_)
                | EventPayload::Compaction(_)
                | EventPayload::Overlay(_)
                | EventPayload::Unknown { .. } => true,
                EventPayload::Event(e) => e.is_turn_start(),
            }
        });
    }

    /// Removes [`ToolCallResponse`]s whose ID doesn't match any
    /// [`ToolCallRequest`] in the stream.
    ///
    /// [`ToolCallRequest`]: crate::event::ToolCallRequest
    fn remove_orphaned_tool_call_responses(&mut self) {
        let request_ids: Vec<String> = self
            .events
            .iter()
            .filter_map(InternalEvent::as_event)
            .filter_map(|e| e.as_tool_call_request())
            .map(|r| r.id.clone())
            .collect();

        self.events.retain(|event| {
            if let Some(event) = event.as_event()
                && let Some(response) = event.as_tool_call_response()
            {
                return request_ids.contains(&response.id);
            }
            true
        });
    }

    /// Removes [`InquiryResponse`]s that have no matching [`InquiryRequest`]
    /// **within the same turn**.
    ///
    /// The ID set is scoped to the containing turn so `InquiryId` reuse across
    /// turns cannot cross-satisfy a pair.
    /// When a legacy two-segment ID collides within a turn, requests and
    /// responses pair by order (each request satisfies at most one response);
    /// the unpaired excess is removed.
    ///
    /// [`InquiryRequest`]: crate::event::InquiryRequest
    /// [`InquiryResponse`]: crate::event::InquiryResponse
    fn remove_orphaned_inquiry_responses(&mut self) {
        let mut request_counts: HashMap<(usize, InquiryId), usize> = HashMap::new();
        let mut turn = 0;
        for event in self.events.iter().filter_map(InternalEvent::as_event) {
            if event.is_turn_start() {
                turn += 1;
            } else if let Some(request) = event.as_inquiry_request() {
                *request_counts
                    .entry((turn, request.id.clone()))
                    .or_default() += 1;
            }
        }

        let mut turn = 0;
        self.events.retain(|event| {
            let Some(event) = event.as_event() else {
                return true;
            };
            if event.is_turn_start() {
                turn += 1;
                return true;
            }
            let Some(response) = event.as_inquiry_response() else {
                return true;
            };
            match request_counts.get_mut(&(turn, response.id().clone())) {
                Some(remaining) if *remaining > 0 => {
                    *remaining -= 1;
                    true
                }
                _ => false,
            }
        });
    }

    /// Removes [`InquiryRequest`]s that have no matching [`InquiryResponse`]
    /// **within the same turn** (see
    /// [`Self::remove_orphaned_inquiry_responses`] for the turn-scoping and
    /// order-pairing rationale).
    ///
    /// [`InquiryRequest`]: crate::event::InquiryRequest
    /// [`InquiryResponse`]: crate::event::InquiryResponse
    fn remove_orphaned_inquiry_requests(&mut self) {
        let unanswered = self.unanswered_inquiry_requests();

        let mut position = 0;
        self.events.retain(|_| {
            let keep = !unanswered.contains(&position);
            position += 1;
            keep
        });
    }

    /// Return the stream indices of [`InquiryRequest`] events that have no
    /// matching [`InquiryResponse`] in the same turn.
    ///
    /// Requests and responses are paired within each turn.
    /// When an inquiry ID appears multiple times in the same turn, each
    /// response pairs with the earliest unmatched request with that ID.
    ///
    /// [`InquiryRequest`]: crate::event::InquiryRequest
    /// [`InquiryResponse`]: crate::event::InquiryResponse
    fn unanswered_inquiry_requests(&self) -> HashSet<usize> {
        let mut response_counts: HashMap<(usize, InquiryId), usize> = HashMap::new();
        let mut turn = 0;
        for event in self.events.iter().filter_map(InternalEvent::as_event) {
            if event.is_turn_start() {
                turn += 1;
            } else if let Some(response) = event.as_inquiry_response() {
                *response_counts
                    .entry((turn, response.id().clone()))
                    .or_default() += 1;
            }
        }

        let mut turn = 0;
        let mut unanswered = HashSet::new();
        for (position, event) in self.events.iter().enumerate() {
            let Some(event) = event.as_event() else {
                continue;
            };
            if event.is_turn_start() {
                turn += 1;
                continue;
            }
            let Some(request) = event.as_inquiry_request() else {
                continue;
            };
            match response_counts.get_mut(&(turn, request.id.clone())) {
                Some(remaining) if *remaining > 0 => *remaining -= 1,
                _ => {
                    unanswered.insert(position);
                }
            }
        }

        unanswered
    }

    /// Return unanswered [`InquiryRequest`] events from the last turn, ordered
    /// from oldest to newest.
    ///
    /// Requests and responses are paired within the turn using the same rules
    /// as [`Self::sanitize`].
    /// Unanswered requests from earlier turns are excluded because completed
    /// turns no longer accept responses.
    ///
    /// [`InquiryRequest`]: crate::event::InquiryRequest
    #[must_use]
    pub fn pending_inquiries(&self) -> Vec<&ConversationEvent> {
        let last_turn = self
            .events
            .iter()
            .rposition(|event| {
                event
                    .as_event()
                    .is_some_and(ConversationEvent::is_turn_start)
            })
            .unwrap_or(0);

        let mut unanswered: Vec<usize> = self
            .unanswered_inquiry_requests()
            .into_iter()
            .filter(|position| *position >= last_turn)
            .collect();
        unanswered.sort_unstable();

        unanswered
            .into_iter()
            .filter_map(|position| self.events[position].as_event())
            .collect()
    }

    /// Ensures the stream has exactly one leading [`TurnStart`] and that all
    /// `TurnStart` indices form a zero-based sequence.
    ///
    /// After filtering, the stream may have multiple stale `TurnStart`s from
    /// earlier turns piled up at the front, or gaps in the index sequence.
    /// This step:
    ///
    /// - Inserts a `TurnStart(0)` if the stream has events but no leading
    ///   `TurnStart`.
    /// - Removes duplicate `TurnStart`s that precede the first `ChatRequest`
    ///   (keeping only the last one).
    /// - Re-indexes all `TurnStart` events to `0, 1, 2, …`.
    fn normalize_turn_starts(&mut self) {
        if self
            .events
            .iter()
            .all(|e| !matches!(&e.payload, EventPayload::Event(event) if !event.is_turn_start()))
        {
            // Stream has no non-TurnStart events, nothing to normalize.
            return;
        }

        // Find the position of the first ChatRequest.
        let first_chat_pos = self.events.iter().position(
            |e| matches!(&e.payload, EventPayload::Event(event) if event.is_chat_request()),
        );

        // Remove all but the last TurnStart before the first ChatRequest. This
        // collapses multiple stale turn markers from filtered turns into a
        // single one.
        if let Some(chat_pos) = first_chat_pos {
            let leading_turn_starts: Vec<usize> = self.events[..chat_pos]
                .iter()
                .enumerate()
                .filter(|(_, e)| matches!(&e.payload, EventPayload::Event(event) if event.is_turn_start()))
                .map(|(i, _)| i)
                .collect();

            if leading_turn_starts.len() > 1 {
                // Keep the last one, remove the rest.
                let to_remove: Vec<usize> =
                    leading_turn_starts[..leading_turn_starts.len() - 1].to_vec();
                let mut idx = 0;
                self.events.retain(|_| {
                    let i = idx;
                    idx += 1;
                    !to_remove.contains(&i)
                });
            }
        }

        // Ensure there's a TurnStart before the first ChatRequest.
        let first_event_is_turn_start = self
            .events
            .iter()
            .any(|e| matches!(&e.payload, EventPayload::Event(event) if event.is_turn_start()))
            && self.events.iter().position(
                |e| matches!(&e.payload, EventPayload::Event(event) if event.is_turn_start()),
            ) < self.events.iter().position(
                |e| matches!(&e.payload, EventPayload::Event(event) if event.is_chat_request()),
            );

        if !first_event_is_turn_start {
            // Find where to insert (right before the first ChatRequest,
            // or at position 0 if there are no ChatRequests).
            let insert_pos = self
                .events
                .iter()
                .position(
                    |e| matches!(&e.payload, EventPayload::Event(event) if event.is_chat_request()),
                )
                .unwrap_or(0);

            let timestamp = self
                .events
                .get(insert_pos)
                .and_then(InternalEvent::as_event)
                .map_or(DateTime::<Utc>::UNIX_EPOCH, |e| e.timestamp);

            self.insert(
                insert_pos,
                EventPayload::Event(Box::new(ConversationEvent::new(
                    TurnStart::default(),
                    timestamp,
                ))),
            );
        }
    }

    /// Injects synthetic [`ToolCallResponse`]s for any [`ToolCallRequest`]s
    /// that lack a matching response.
    ///
    /// This can happen when the user interrupts tool execution (e.g. Ctrl+C →
    /// "save & exit") after the request has been streamed but before responses
    /// are recorded.
    /// Providers such as Anthropic reject streams where a `tool_use` block has
    /// no corresponding `tool_result`.
    ///
    /// The synthetic responses carry an error message explaining the
    /// interruption, preserving the context that a tool call was attempted.
    ///
    /// [`ToolCallRequest`]: crate::event::ToolCallRequest
    pub fn sanitize_orphaned_tool_calls(&mut self) {
        // Collect IDs that already have a response.
        let mut response_ids: Vec<String> = Vec::new();
        for event in &self.events {
            if let Some(event) = event.as_event()
                && let EventKind::ToolCallResponse(resp) = &event.kind
            {
                response_ids.push(resp.id.clone());
            }
        }

        // Walk the events to find orphaned request positions.
        // Collect (index, id) pairs for requests that lack a response.
        #[expect(clippy::needless_collect, reason = "borrow checker")]
        let orphans: Vec<(usize, String, DateTime<Utc>)> = self
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| {
                event.as_event().and_then(|event| {
                    event.as_tool_call_request().and_then(|request| {
                        (!response_ids.contains(&request.id))
                            .then(|| (i, request.id.clone(), event.timestamp))
                    })
                })
            })
            .collect();

        // Insert synthetic responses directly after each orphaned request.
        // Iterate in reverse so earlier indices remain valid.
        for (pos, id, timestamp) in orphans.into_iter().rev() {
            self.insert(
                pos + 1,
                EventPayload::Event(Box::new(ConversationEvent::new(
                    ToolCallResponse {
                        id,
                        result: Err("Tool call was interrupted.".to_string()),
                    },
                    timestamp,
                ))),
            );
        }
    }
}
