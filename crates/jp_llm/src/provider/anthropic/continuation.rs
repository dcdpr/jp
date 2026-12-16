//! Reasoning produced in response to a continued assistant message.
//!
//! When a conversation ends with an assistant message, `create_request` omits
//! that message's thinking and appends [`CONTINUE_MESSAGE`] as a user message.
//! Neither change is persisted.
//! On later requests, the continuation's thinking would appear after a
//! different message prefix than the one it was generated from, causing models
//! with preserved thinking to reject or drop the block.
//!
//! [`is_continuation`] detects such a request, and [`unsign`] removes the
//! thinking signature and redacted-thinking payload from response events.
//! Unsigned reasoning is persisted and displayed, but omitted from future
//! requests to Anthropic.

use async_anthropic::types::{CreateMessagesRequest, MessageContent, MessageRole};

use super::{REDACTED_THINKING_KEY, THINKING_SIGNATURE_KEY};
use crate::{event::Event, provider::CONTINUE_MESSAGE};

/// Whether `request` ends with the [`CONTINUE_MESSAGE`] user message.
pub(super) fn is_continuation(request: &CreateMessagesRequest) -> bool {
    request.messages.last().is_some_and(|message| {
        message.role == MessageRole::User
            && matches!(
                message.content.0.as_slice(),
                [MessageContent::Text(text)] if text.text == CONTINUE_MESSAGE
            )
    })
}

/// Remove the thinking signature and redacted-thinking payload from `event`.
///
/// Leaves all other metadata and event variants unchanged.
pub(super) fn unsign(mut event: Event) -> Event {
    if let Event::Part { metadata, .. } | Event::Flush { metadata, .. } = &mut event {
        metadata.remove(THINKING_SIGNATURE_KEY);
        metadata.remove(REDACTED_THINKING_KEY);
    }

    event
}

#[cfg(test)]
#[path = "continuation_tests.rs"]
mod tests;
