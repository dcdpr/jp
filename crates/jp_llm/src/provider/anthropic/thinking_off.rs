//! Replayed thinking in Anthropic requests with thinking off.
//!
//! A model with preserved thinking checks each replayed `thinking` block
//! against the preceding `system`, `tools`, and messages.
//! A request with `thinking: disabled` or `thinking: between_tools` cannot
//! carry `thinking.block_binding`, so the API cannot drop a block that fails
//! that check.
//! [`omit_earlier_thinking`] is the entry point: it removes the thinking blocks
//! of earlier turns from such a request, and keeps those of the turn in
//! progress.
//! The request then holds no earlier block that could fail the check.
//!
//! Such a request also carries the `thinking-binding-controls-2026-08-01` beta
//! header without a `block_binding`.
//! The header changes nothing the model receives, and makes the response list
//! each block that failed the check and reached the model anyway as a
//! `thinking_mismatch_allowed` entry in `input_transformations`, which the
//! provider logs.
//!
//! See:
//! <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>

use async_anthropic::types::{CreateMessagesRequest, ExtendedThinking, Message, MessageRole};
use tracing::debug;

use super::{
    block_binding::{PRESERVED_THINKING, THINKING_BINDING_BETA},
    is_thinking_block,
    thinking_repair::is_tool_result_message,
};
use crate::model::ModelDetails;

/// Remove the thinking blocks of earlier turns from `request` when it has
/// thinking off and `model` has preserved thinking.
///
/// The turn in progress starts at the last user message that is not purely tool
/// results, which is how Anthropic groups messages into turns.
/// Its thinking blocks stay, so the reasoning behind a pending tool call is
/// replayed with the tool result.
///
/// An assistant message left without content is removed, and the user messages
/// on either side of it are joined into one, so the request keeps alternating
/// roles.
/// Thinking of the turn in progress produced before that join, with reasoning
/// on, follows a different message layout; T-21hnb0y tracks that case.
///
/// The request gets the `thinking-binding-controls-2026-08-01` beta header,
/// whether or not any thinking was omitted, so the response reports a remaining
/// block that failed the prefix check.
///
/// A request with any other `thinking` setting, or none, is left unchanged, as
/// is a request to a model without preserved thinking: the API ignores the
/// thinking of earlier turns there.
pub(super) fn omit_earlier_thinking(request: &mut CreateMessagesRequest, model: &ModelDetails) {
    let thinking_off = matches!(
        request.thinking,
        Some(ExtendedThinking::BetweenTools | ExtendedThinking::Disabled)
    );
    if !thinking_off || !model.features.contains(&PRESERVED_THINKING) {
        return;
    }

    if !request
        .betas
        .iter()
        .any(|beta| beta == THINKING_BINDING_BETA)
    {
        request.betas.push(THINKING_BINDING_BETA.to_owned());
    }

    let turn_start = request
        .messages
        .iter()
        .rposition(|msg| msg.role == MessageRole::User && !is_tool_result_message(msg))
        .unwrap_or(0);

    let mut omitted = 0;
    for message in &mut request.messages[..turn_start] {
        if message.role != MessageRole::Assistant {
            continue;
        }

        let count = message.content.0.len();
        message
            .content
            .0
            .retain(|content| !is_thinking_block(content));
        omitted += count - message.content.0.len();
    }

    if omitted == 0 {
        return;
    }

    remove_empty_assistant_messages(&mut request.messages);
    debug!(
        omitted,
        "Omitted the thinking of earlier turns from a request with thinking off."
    );
}

/// Remove every assistant message without content, joining the user messages
/// that become adjacent.
///
/// The API reads consecutive user messages as one, so joining them keeps every
/// message position in the request matching the position the API reports in an
/// error.
fn remove_empty_assistant_messages(messages: &mut Vec<Message>) {
    let mut index = 0;
    while index < messages.len() {
        let message = &messages[index];
        if message.role != MessageRole::Assistant || !message.content.0.is_empty() {
            index += 1;
            continue;
        }

        messages.remove(index);
        if index > 0 && index < messages.len() && messages[index - 1].role == messages[index].role {
            let next = messages.remove(index);
            messages[index - 1].content.0.extend(next.content.0);
        }
    }
}

#[cfg(test)]
#[path = "thinking_off_tests.rs"]
mod tests;
