//! Omit earlier thinking blocks from Anthropic requests with thinking off.
//!
//! A model with preserved thinking checks each replayed `thinking` block
//! against the preceding `system`, `tools`, and messages.
//! A request with `thinking: disabled` or `thinking: between_tools` cannot
//! carry `thinking.block_binding`, so the API cannot drop a block that fails
//! that check.
//! [`omit_earlier_thinking`] is the entry point: it removes earlier turns'
//! thinking blocks from such a request while keeping the current turn's
//! thinking blocks.
//!
//! Such a request also carries the `thinking-binding-controls-2026-08-01` beta
//! header without a `block_binding`.
//! The header does not change what the model receives.
//! Instead, it instructs the API to report any block that failed the prefix
//! check as a `thinking_mismatch_allowed` entry in `input_transformations`,
//! which the provider logs.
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

/// Remove earlier turns' thinking blocks from `request` when thinking is off
/// (`disabled` or `between_tools`) and `model` supports preserved thinking.
///
/// The current turn starts at the last user message that is not purely tool
/// results, matching how Anthropic groups messages into turns.
/// Current-turn thinking blocks are kept so the reasoning behind a pending tool
/// call is replayed with its tool result.
///
/// If removing thinking blocks leaves an assistant message empty, that message
/// is removed and the adjacent user messages are merged to preserve alternating
/// roles.
/// Current-turn thinking produced with reasoning enabled before that merge has
/// a different message layout; T-21hnb0y tracks that case.
///
/// Adds the `thinking-binding-controls-2026-08-01` beta header even when no
/// thinking blocks are omitted, so the response still reports any remaining
/// block that fails the prefix check.
///
/// Leaves `request` unchanged for other `thinking` modes, when `thinking` is
/// unset, or when `model` does not support preserved thinking (where the API
/// ignores earlier turns' thinking).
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
        "Omitted earlier turns' thinking blocks from request with thinking off."
    );
}

/// Remove empty assistant messages and merge any user messages that become
/// adjacent.
///
/// The API merges consecutive user messages, so merging them here keeps message
/// indices aligned with the positions the API reports in errors.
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
