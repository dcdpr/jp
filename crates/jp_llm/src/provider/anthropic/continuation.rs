//! Requests for a conversation that ends with an assistant message.
//!
//! A response that fails or is interrupted leaves its completed content at the
//! end of the conversation, so the next request finds an assistant message
//! where it expects a user message.
//! [`continue_trailing_assistant`] is the entry point: it removes the thinking
//! from that message, and returns the [`Continuation`] the request performs.
//!
//! Neither the removal nor the continue message is persisted.
//! A model with preserved thinking checks each replayed `thinking` block
//! against the content that preceded it when it was produced, and rejects or
//! drops a block replayed after different content.
//! [`Continuation::apply`] changes the events of the response so that later
//! requests replay only thinking that passes that check.

use async_anthropic::types::{Message, MessageContent, MessageContentList, MessageRole};
use async_stream::try_stream;
use futures::TryStreamExt as _;
use tracing::debug;

use super::{
    REDACTED_THINKING_KEY, THINKING_SIGNATURE_KEY, is_thinking_block,
    thinking_repair::thinking_block_patch,
};
use crate::{
    event::{Event, EventPatch},
    model::ModelDetails,
    provider::CONTINUE_MESSAGE,
    stream::EventStream,
};

/// How a request continues a response that left an assistant message at the end
/// of the conversation.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Continuation {
    /// The assistant message held only thinking and is removed, so the request
    /// repeats the request whose response produced that thinking, and the
    /// response starts over.
    ///
    /// The new response is produced without the removed thinking before it, so
    /// later requests must replay the new response without that thinking.
    Restart {
        /// Patches that strip the provider metadata from the stored events of
        /// the removed thinking blocks.
        superseded: Vec<EventPatch>,
    },

    /// The assistant message is sent without its thinking, followed by
    /// [`CONTINUE_MESSAGE`] as a user message, and the response resumes it.
    ///
    /// The thinking of the response follows the continue message, which later
    /// requests do not carry.
    Resume,
}

impl Continuation {
    /// Transform the `events` of the response to a request that performs this
    /// continuation, so that later requests replay only thinking that passes
    /// Anthropic's prefix check.
    ///
    /// - [`Self::Restart`] yields an [`Event::Patch`] with the `superseded`
    ///   patches directly before the first [`Event::Part`].
    ///   A response that ends without a part yields no patch.
    /// - [`Self::Resume`] removes the thinking signature and redacted-thinking
    ///   payload from every event.
    ///   The reasoning of the response is then stored and displayed, and
    ///   omitted from later requests.
    pub(super) fn apply(self, events: EventStream) -> EventStream {
        match self {
            Self::Restart { superseded } => supersede(events, superseded),
            Self::Resume => Box::pin(events.map_ok(unsign)),
        }
    }
}

/// Remove thinking from the assistant message at the end of `messages`, and
/// return how a request to `model` continues that message.
///
/// Anthropic rejects native `thinking` and `redacted_thinking` blocks in an
/// assistant message that ends a request: once a turn has been resumed or
/// replayed, the block sequence no longer matches a single original generation
/// and the API fails with `thinking blocks ... cannot be modified`.
/// The reasoning cannot be sent as text either, so the model continues from its
/// visible output alone.
/// Thinking in earlier messages is kept, as the API requires for tool-use
/// reasoning continuity.
///
/// What remains of the message decides the continuation:
///
/// - No content: the message is removed, and the result is
///   [`Continuation::Restart`].
/// - Content, and `model` does not support prefill: [`CONTINUE_MESSAGE`] is
///   appended as a user message, and the result is [`Continuation::Resume`].
/// - Content, and `model` supports prefill: the message stays last, the model
///   continues it directly, and the result is `None`.
///
/// Returns `None` and leaves `messages` unchanged when they do not end with an
/// assistant message.
pub(super) fn continue_trailing_assistant(
    messages: &mut Vec<Message>,
    model: &ModelDetails,
) -> Option<Continuation> {
    let last = messages
        .last_mut()
        .filter(|message| message.role == MessageRole::Assistant)?;

    let (thinking, content): (Vec<_>, Vec<_>) =
        last.content.0.drain(..).partition(is_thinking_block);
    if !thinking.is_empty() {
        debug!(
            dropped = thinking.len(),
            "Dropped thinking from the continued assistant message."
        );
    }

    if content.is_empty() {
        messages.pop();

        return Some(Continuation::Restart {
            superseded: thinking.iter().filter_map(thinking_block_patch).collect(),
        });
    }

    last.content.0 = content;
    if model.supports_prefill() {
        return None;
    }

    debug!("Injecting synthetic continue message (model does not support prefill).");
    messages.push(Message {
        role: MessageRole::User,
        content: MessageContentList(vec![MessageContent::Text(CONTINUE_MESSAGE.into())]),
    });

    Some(Continuation::Resume)
}

/// Yield `patches` as one [`Event::Patch`] directly before the first
/// [`Event::Part`] of `events`.
fn supersede(events: EventStream, patches: Vec<EventPatch>) -> EventStream {
    // The patch waits for the first part. A restarted request that is rejected,
    // or that fails before any content arrives, produces nothing to replace the
    // removed thinking, which stays valid where it is stored.
    let mut pending = Some(patches);

    Box::pin(try_stream!({
        for await event in events {
            let event = event?;
            if matches!(event, Event::Part { .. })
                && let Some(patches) = pending.take()
            {
                debug!(
                    patches = patches.len(),
                    "Unsigning the thinking of the failed attempt, which the restarted response \
                     replaces."
                );
                yield Event::Patch(patches);
            }

            yield event;
        }

        return;
    }))
}

/// Remove the thinking signature and redacted-thinking payload from `event`.
///
/// Leaves all other metadata and event variants unchanged.
fn unsign(mut event: Event) -> Event {
    if let Event::Part { metadata, .. } | Event::Flush { metadata, .. } = &mut event {
        metadata.remove(THINKING_SIGNATURE_KEY);
        metadata.remove(REDACTED_THINKING_KEY);
    }

    event
}

#[cfg(test)]
#[path = "continuation_tests.rs"]
mod tests;
