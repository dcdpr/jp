//! Reasoning produced in response to a continued assistant message.
//!
//! When a conversation ends with an assistant message, `create_request` omits
//! that message's thinking and appends [`CONTINUE_MESSAGE`] as a user message.
//! Neither change is stored, so a later request places the continuation's
//! thinking after content other than what it was produced after, and a model
//! with preserved thinking rejects or drops it.
//!
//! [`is_continuation`] detects such a request, and [`unsign`] removes the
//! thinking signature and redacted-thinking payload from an event of its
//! response.
//! Unsigned reasoning is stored and shown, but never sent back to Anthropic.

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
/// Other metadata, and events other than `Part` and `Flush`, are left
/// unchanged.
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
