//! Preserved-thinking controls for Anthropic requests.
//!
//! A model with preserved thinking checks each replayed `thinking` block
//! against the preceding `system`, `tools`, and messages.
//! [`block_binding`] is the entry point: it returns the `ThinkingBlockBinding`
//! for models with preserved thinking.
//! [`require_beta`] adds the required beta header to requests that carry a
//! `block_binding`.
//! [`input_transformations`] extracts the `input_transformations` reported in a
//! stream event.
//!
//! See:
//! <https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks>

use async_anthropic::types::{
    CreateMessagesRequest, ExtendedThinking, InputTransformation, MessagesStreamEvent,
    PrefixMismatchBehavior, ThinkingBlockBinding,
};
use tracing::debug;

use crate::model::ModelDetails;

/// The beta feature that enables `thinking.block_binding` in requests and adds
/// `input_transformations` to responses.
///
/// Added per request when `block_binding` is set rather than configured on the
/// client.
pub(super) const THINKING_BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

/// Feature flag: the model has preserved thinking, so it runs the prefix check
/// on replayed thinking blocks.
pub(super) const PRESERVED_THINKING: &str = "preserved-thinking";

/// Return the `block_binding` for an adaptive-thinking request to `model`.
///
/// Returns `drop_block` when `model` has preserved thinking, and `None`
/// otherwise.
/// Only `thinking: adaptive` accepts `block_binding`: the API rejects it on
/// requests with thinking disabled or `between_tools`.
/// Call [`require_beta`] on any request that includes this binding.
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

/// Return the `input_transformations` slice from `event`, if present.
///
/// `message_start` carries the list for the initial request.
/// After a mid-stream fallback, `message_delta` carries a replacement list.
/// Because the provider terminates the stream at a `fallback` block before that
/// `message_delta` arrives, the replacement list is not read during normal
/// streaming.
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

/// Log each entry in `event`'s `input_transformations` at `debug` level.
///
/// Entries are logged as received regardless of their `type` or `reason`:
/// Anthropic adds values to both and asks clients to ignore unknown values.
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
