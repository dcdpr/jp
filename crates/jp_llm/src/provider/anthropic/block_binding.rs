//! Preserved-thinking controls for Anthropic requests.
//!
//! A model with preserved thinking checks each replayed `thinking` block
//! against the `system`, `tools`, and messages that preceded it.
//! [`block_binding`] is the entry point: it decides whether a request asks the
//! API to omit the blocks that fail that check.
//! [`require_beta`] adds the beta header such a request needs.
//! [`input_transformations`] reads the blocks a response reports as omitted.
//!
//! See:
//! <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>

use async_anthropic::types::{
    CreateMessagesRequest, ExtendedThinking, InputTransformation, MessagesStreamEvent,
    PrefixMismatchBehavior, ThinkingBlockBinding,
};
use tracing::debug;

use crate::model::ModelDetails;

/// The beta feature that admits `thinking.block_binding` in a request and adds
/// `input_transformations` to its response.
///
/// Sent with the requests that carry a `block_binding`, and not configured on
/// the client.
pub(super) const THINKING_BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

/// Feature flag: the model has preserved thinking, so it runs the prefix check
/// on replayed thinking blocks.
pub(super) const PRESERVED_THINKING: &str = "preserved-thinking";

/// The `block_binding` of an adaptive-thinking request to `model`.
///
/// Returns `drop_block` when `model` has preserved thinking, and `None`
/// otherwise.
/// Only `thinking: adaptive` accepts the result: the API rejects
/// `block_binding` on a request with thinking disabled or `between_tools`.
/// A request that carries the result also needs [`require_beta`].
pub(super) fn block_binding(model: &ModelDetails) -> Option<ThinkingBlockBinding> {
    model
        .features
        .contains(&PRESERVED_THINKING)
        .then_some(ThinkingBlockBinding {
            prefix_mismatch_behavior: PrefixMismatchBehavior::DropBlock,
        })
}

/// Add [`THINKING_BINDING_BETA`] to the betas of `request` if it carries a
/// `block_binding`.
///
/// The API rejects a `block_binding` sent without the header.
/// A request without a `block_binding` is left unchanged.
pub(super) fn require_beta(request: &mut CreateMessagesRequest) {
    let bound = matches!(
        &request.thinking,
        Some(ExtendedThinking::Adaptive {
            block_binding: Some(_),
            ..
        })
    );

    if bound
        && !request
            .betas
            .iter()
            .any(|beta| beta == THINKING_BINDING_BETA)
    {
        request.betas.push(THINKING_BINDING_BETA.to_owned());
    }
}

/// Replace the prefix-mismatch behavior of `request`'s `block_binding`.
///
/// A request without a `block_binding` is left unchanged.
pub(super) fn set_prefix_mismatch_behavior(
    request: &mut CreateMessagesRequest,
    behavior: PrefixMismatchBehavior,
) {
    if let Some(ExtendedThinking::Adaptive {
        block_binding: Some(binding),
        ..
    }) = &mut request.thinking
    {
        binding.prefix_mismatch_behavior = behavior;
    }
}

/// The `input_transformations` list `event` carries, if any.
///
/// `message_start` carries the list for the request.
/// After a mid-stream fallback, `message_delta` carries the list that replaces
/// it.
/// The provider ends the response at a `fallback` block, before that
/// `message_delta` arrives, so it does not read the replacement list.
pub(super) fn input_transformations(event: &MessagesStreamEvent) -> Option<&[InputTransformation]> {
    match event {
        MessagesStreamEvent::MessageStart { message, .. } => {
            message.input_transformations.as_deref()
        }
        MessagesStreamEvent::MessageDelta {
            input_transformations,
            ..
        } => input_transformations.as_deref(),
        _ => None,
    }
}

/// Log each entry of the `input_transformations` list `event` carries, at
/// `debug`.
///
/// Entries are logged as received, whatever their `type` or `reason`: Anthropic
/// adds values to both and asks clients to ignore unknown ones.
pub(super) fn log_input_transformations(event: &MessagesStreamEvent) {
    for entry in input_transformations(event).unwrap_or_default() {
        debug!(
            "type" = %entry.kind,
            reason = entry.reason.as_deref().unwrap_or_default(),
            path = entry.path.as_deref().unwrap_or_default(),
            "Anthropic reported an input transformation."
        );
    }
}

#[cfg(test)]
#[path = "block_binding_tests.rs"]
mod tests;
