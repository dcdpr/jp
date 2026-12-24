//! Repairs Anthropic requests rejected over a `thinking` block.
//!
//! [`thinking_repair`] is the entry point.
//! Given a request and an API error, it classifies the rejection and returns a
//! user-facing notice along with patches that strip provider metadata from the
//! rejected reasoning events.
//! When rebuilt after those patches are recorded, the request omits that
//! reasoning.

use std::ops::RangeInclusive;

use async_anthropic::types;
use tracing::{debug, warn};

use super::{REDACTED_THINKING_KEY, THINKING_SIGNATURE_KEY, is_thinking_block};
use crate::{
    error::{StreamError, StreamErrorKind},
    event::{EventMatcher, EventPatch, PatchAction},
};

/// Why the API refused a thinking block.
///
/// All variants are repaired the same way: removing a block's metadata so
/// subsequent requests omit the reasoning instead of sending a native thinking
/// block.
/// They differ in which blocks the repair covers, and in where
/// [`fallback_thinking_block`] searches when the error carries no usable
/// position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkingRejection {
    /// An invalid `signature` on a thinking block.
    ///
    /// Any block in the request can carry a stale signature.
    InvalidSignature,

    /// Thinking blocks in the latest assistant message were modified.
    ///
    /// This always concerns the final assistant turn, whatever position the
    /// message names.
    UnmodifiableTurn,

    /// A thinking block follows content that changed after the block was
    /// produced: `system`, `tools`, or an earlier message.
    ///
    /// The API names the first such block, and every thinking block after it
    /// follows the same changed content.
    PrefixMismatch,
}

impl ThinkingRejection {
    /// The user-facing notice for a repair that omits `count` reasoning blocks
    /// from the retried request and subsequent requests.
    fn notice(self, count: usize) -> String {
        let cause = match self {
            Self::InvalidSignature => "its signature is invalid",
            Self::UnmodifiableTurn => "it no longer matches the original response",
            Self::PrefixMismatch => "the conversation before it changed",
        };
        let blocks = if count == 1 { "block" } else { "blocks" };

        format!(
            "Anthropic rejected earlier reasoning because {cause}. Retrying without {count} \
             reasoning {blocks}; later requests omit that reasoning too, and the model may redo \
             it."
        )
    }
}

/// Build a repair (user-facing notice and event patches) for an Anthropic
/// request rejected over a `thinking` block.
///
/// Anthropic answers such a request with a 400 `invalid_request_error`, which
/// reaches the caller either at request admission or as a stream error.
/// Both routes repair the same way: strip the offending metadata from the
/// conversation and ask the caller to retry.
/// The notice reports how many reasoning blocks the patches omit and why.
///
/// Returns `None` if the error is unrelated or no thinking block can be
/// located.
pub(super) fn thinking_repair(
    request: &types::CreateMessagesRequest,
    error: &StreamError,
) -> Option<(String, Vec<EventPatch>)> {
    let rejection = classify_thinking_rejection(error)?;
    let patches = build_thinking_patches(request, error, rejection)?;

    warn!(
        ?rejection,
        patches = patches.len(),
        "Thinking block rejected by the API, patching history and retrying: {error}"
    );

    Some((rejection.notice(patches.len()), patches))
}

/// Classify an Anthropic `invalid_request_error` about a `thinking` block the
/// API refuses to accept.
///
/// Returns `None` for every other error.
fn classify_thinking_rejection(error: &StreamError) -> Option<ThinkingRejection> {
    if error.kind != StreamErrorKind::Other {
        return None;
    }

    let message = error.message();
    if !(message.contains("invalid_request_error") && message.contains("thinking")) {
        return None;
    }

    // Tested first: prefix-mismatch errors open with the generic signature
    // wording, and Anthropic documents this phrase as the stable substring to
    // match.
    if message.contains("bound to a different conversation") {
        return Some(ThinkingRejection::PrefixMismatch);
    }

    // Tested before the signature wording: the unmodifiable-blocks message names
    // `thinking` blocks without mentioning a signature, and if an error
    // mentions both, `UnmodifiableTurn` is more specific.
    if message.contains("cannot be modified") {
        return Some(ThinkingRejection::UnmodifiableTurn);
    }

    message
        .contains("signature")
        .then_some(ThinkingRejection::InvalidSignature)
}

/// Extract `(N, M)` from an Anthropic error message like
/// `"messages.N.content.M: Invalid 'signature' ..."`.
///
/// The meaning of `(N, M)` depends on the rejection:
///
/// - For [`ThinkingRejection::PrefixMismatch`], it is a direct index into
///   `request.messages[]` and that message's content.
/// - For the other rejections, it is a **logical turn** and a flat content
///   index within that turn, which [`resolve_turn_position`] maps to message
///   and content-block indices in the request.
fn parse_signature_error_position(msg: &str) -> Option<(usize, usize)> {
    let rest = msg.split("messages.").nth(1)?;
    let dot = rest.find('.')?;

    let message_index = rest[..dot].parse().ok()?;
    let rest = rest.get(dot + 1..)?.strip_prefix("content.")?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let content_index = rest[..end].parse().ok()?;

    Some((message_index, content_index))
}

/// Map an Anthropic logical-turn position to a `(msg_idx, content_idx)` pair in
/// our `request.messages[]` array.
///
/// The Anthropic API groups messages into logical turns: a user turn is a
/// single non-tool-result user message, and an assistant turn spans from the
/// first assistant message through all subsequent tool-result / assistant pairs
/// until the next real user message.
/// Content blocks are flat-indexed across all messages within a turn.
fn resolve_turn_position(
    messages: &[types::Message],
    turn_idx: usize,
    flat_content_idx: usize,
) -> Option<(usize, usize)> {
    let mut current_turn = 0;
    let mut i = 0;

    while i < messages.len() {
        let turn_start = i;

        // Advance past all messages belonging to this turn.
        i += 1;
        if messages[turn_start].role == types::MessageRole::Assistant {
            // Assistant turns include subsequent tool-result user messages and
            // assistant continuations until a non-tool-result user message
            // appears.
            while i < messages.len() {
                if messages[i].role == types::MessageRole::User
                    && !is_tool_result_message(&messages[i])
                {
                    break;
                }
                i += 1;
            }
        }

        if current_turn == turn_idx {
            let mut flat = 0;
            for (mi, msg) in messages.iter().enumerate().take(i).skip(turn_start) {
                for (ci, _) in msg.content.0.iter().enumerate() {
                    if flat == flat_content_idx {
                        return Some((mi, ci));
                    }
                    flat += 1;
                }
            }
            return None;
        }

        current_turn += 1;
    }

    None
}

/// Returns `true` if every content block in the message is a `ToolResult`.
pub(super) fn is_tool_result_message(msg: &types::Message) -> bool {
    !msg.content.0.is_empty()
        && msg
            .content
            .0
            .iter()
            .all(|c| matches!(c, types::MessageContent::ToolResult(_)))
}

/// Build [`EventPatch`] instructions for the thinking blocks the API refused.
///
/// The caller yields these as [`Event::Patch`] to strip the provider metadata
/// from the conversation stream.
/// On the next request rebuild, [`convert_event`] omits reasoning events that
/// carry no signature or redacted payload.
///
/// A [`ThinkingRejection::PrefixMismatch`] strips the block the API named and
/// every thinking block after it; see [`prefix_mismatch_patches`].
///
/// For the other rejections, a rejected block strips every `thinking` and
/// `redacted_thinking` block in the assistant turn containing it.
/// Anthropic treats that turn as one assistant message and requires its
/// thinking blocks back intact, so dropping a subset is rejected with `thinking
/// blocks ... cannot be modified`; dropping all of them leaves only text and
/// tool use, which the API accepts.
///
/// This applies to any turn, not only the newest.
/// Models that retain prior turns' thinking validate those turns too, so a
/// partial strip anywhere is refused.
/// Dropping the rest of the turn's reasoning lets the repair converge in one
/// round per broken turn instead of one round per message.
///
/// When the error carries no usable position (unparseable, unresolvable, or
/// resolving to a turn with no native thinking), [`fallback_thinking_block`]
/// selects a target based on `rejection`.
/// Both paths resolve to a turn and patch every thinking block in it.
///
/// Returns `None` if no thinking block can be located.
///
/// [`Event::Patch`]: crate::event::Event::Patch
/// [`convert_event`]: super::convert_event
fn build_thinking_patches(
    request: &types::CreateMessagesRequest,
    error: &StreamError,
    rejection: ThinkingRejection,
) -> Option<Vec<EventPatch>> {
    let api_position = parse_signature_error_position(error.message());

    // A prefix mismatch invalidates blocks across turns, and its position
    // indexes `request.messages` directly rather than logical turns.
    if rejection == ThinkingRejection::PrefixMismatch {
        return prefix_mismatch_patches(request, api_position);
    }

    let msg_idx = api_position
        .and_then(|(turn, flat)| resolve_turn_position(&request.messages, turn, flat))
        .map(|(msg_idx, _)| msg_idx)
        // A position can resolve into a turn that holds no native thinking, if
        // our turn model disagrees with the one the API reports against. Treat
        // that like an unusable position rather than patching nothing.
        .filter(|&msg_idx| !turn_thinking_blocks(request, msg_idx).is_empty())
        .or_else(|| fallback_thinking_block(request, rejection).map(|(msg_idx, _)| msg_idx))?;

    let patches: Vec<EventPatch> = turn_thinking_blocks(request, msg_idx)
        .into_iter()
        .filter_map(|(mi, ci)| identify_thinking_block(request, mi, ci))
        .map(|(key, value)| thinking_patch(key, value))
        .collect();

    debug!(
        ?api_position,
        msg_idx,
        patches = patches.len(),
        "Located the turn rejected by the API."
    );

    (!patches.is_empty()).then_some(patches)
}

/// Build the patches for a [`ThinkingRejection::PrefixMismatch`]: the thinking
/// block the API named and every thinking block after it.
///
/// `api_position` indexes `request.messages[]` and that message's content.
/// The API names the first invalid block, so the blocks before it keep their
/// metadata.
/// If the named block sits in a run of consecutive thinking blocks, the patches
/// start at the first block of that run; see [`thinking_run_start`].
///
/// The position is read as a message index because `convert_events` merges
/// consecutive messages of one role, so the request alternates roles.
/// The API counts a consecutive same-role message or a `role: "system"` message
/// as part of the preceding message; if a request contains either, every
/// thinking block must be stripped instead.
///
/// If `api_position` does not name a thinking block, the patches cover every
/// thinking block in the request.
/// Stripping a subset without knowing which blocks are invalid can leave a gap
/// between thinking blocks, which the API also rejects.
///
/// Returns `None` if the request holds no thinking block.
fn prefix_mismatch_patches(
    request: &types::CreateMessagesRequest,
    api_position: Option<(usize, usize)>,
) -> Option<Vec<EventPatch>> {
    let start = api_position
        .filter(|&(msg_idx, content_idx)| {
            identify_thinking_block(request, msg_idx, content_idx).is_some()
        })
        .or_else(|| fallback_thinking_block(request, ThinkingRejection::PrefixMismatch))
        .map(|position| thinking_run_start(request, position))?;

    let patches: Vec<EventPatch> = thinking_blocks_from(request, start)
        .into_iter()
        .filter_map(|(mi, ci)| identify_thinking_block(request, mi, ci))
        .map(|(key, value)| thinking_patch(key, value))
        .collect();

    debug!(
        ?api_position,
        ?start,
        patches = patches.len(),
        "Located the thinking blocks invalidated by a prefix change."
    );

    Some(patches)
}

/// Where to look for the offending thinking block when the error carries no
/// position, or names one that does not resolve.
///
/// A turn-scoped rejection identifies the final assistant turn even without a
/// position, so the search stays inside it: stripping a block from an earlier
/// turn cannot satisfy that complaint, and costs a valid signature per attempt.
/// A stale signature can sit anywhere, so that search starts at the oldest
/// block and later rounds walk forward.
/// A prefix mismatch without a position leaves no block known to be valid, so
/// it starts at the oldest block as well.
fn fallback_thinking_block(
    request: &types::CreateMessagesRequest,
    rejection: ThinkingRejection,
) -> Option<(usize, usize)> {
    match rejection {
        ThinkingRejection::UnmodifiableTurn => last_turn_thinking_block(request),
        ThinkingRejection::InvalidSignature | ThinkingRejection::PrefixMismatch => {
            find_oldest_thinking_block(request)
        }
    }
}

/// The newest thinking-bearing message in the final assistant turn, with the
/// content index of its first thinking block.
///
/// Returns `None` when that turn carries no native thinking block, which leaves
/// the caller reporting the error rather than patching something unrelated.
fn last_turn_thinking_block(request: &types::CreateMessagesRequest) -> Option<(usize, usize)> {
    let turn = last_assistant_turn(&request.messages)?;

    turn.rev().find_map(|msg_idx| {
        thinking_block_indices(request, msg_idx)
            .first()
            .map(|&content_idx| (msg_idx, content_idx))
    })
}

/// Build the patch that strips the provider metadata from the stored event of
/// the `thinking` or `redacted_thinking` block `content`.
///
/// Returns `None` if `content` is any other kind of block.
pub(super) fn thinking_block_patch(content: &types::MessageContent) -> Option<EventPatch> {
    let (key, value) = thinking_block_metadata(content)?;

    Some(thinking_patch(key, value))
}

/// Build a patch that strips a thinking block's provider metadata, so
/// subsequent requests omit the event's reasoning instead of sending a native
/// thinking block.
fn thinking_patch(key: &'static str, value: String) -> EventPatch {
    EventPatch {
        matcher: EventMatcher::MetadataValue {
            key: key.to_owned(),
            value,
        },
        action: PatchAction::RemoveMetadata(key.to_owned()),
    }
}

/// Messages that make up the final assistant turn.
///
/// Anthropic groups an assistant turn from its first assistant message through
/// every following tool-result and assistant message, and treats that whole
/// span as one "latest assistant message".
/// The span ends at the last assistant message and begins right after the most
/// recent user message before it that is not purely tool results.
/// A user prompt appended after the turn opens the next turn without shortening
/// this one, so a wedged turn is still repairable on the first request of the
/// following turn.
///
/// Returns `None` when the request holds no assistant message.
fn last_assistant_turn(messages: &[types::Message]) -> Option<RangeInclusive<usize>> {
    let end = messages
        .iter()
        .rposition(|msg| msg.role == types::MessageRole::Assistant)?;

    let start = messages[..end]
        .iter()
        .rposition(|msg| msg.role == types::MessageRole::User && !is_tool_result_message(msg))
        .map_or(0, |idx| idx + 1);

    Some(start..=end)
}

/// Messages that make up the assistant turn containing `msg_idx`.
///
/// The turn begins right after the most recent user message before `msg_idx`
/// that is not purely tool results, and ends just before the next such message
/// (or at the end of the request).
/// This is the span Anthropic reports as a single logical message in error
/// positions, so a repair must patch the entire span together.
fn assistant_turn_containing(messages: &[types::Message], msg_idx: usize) -> RangeInclusive<usize> {
    let starts_turn =
        |msg: &types::Message| msg.role == types::MessageRole::User && !is_tool_result_message(msg);

    let start = messages[..msg_idx]
        .iter()
        .rposition(starts_turn)
        .map_or(0, |idx| idx + 1);

    let end = messages
        .iter()
        .enumerate()
        .skip(msg_idx + 1)
        .find(|(_, msg)| starts_turn(msg))
        .map_or(messages.len(), |(idx, _)| idx)
        .saturating_sub(1);

    start..=end
}

/// Every thinking and redacted-thinking block in the assistant turn containing
/// `msg_idx`, as `(msg_idx, content_idx)` pairs in request order.
fn turn_thinking_blocks(
    request: &types::CreateMessagesRequest,
    msg_idx: usize,
) -> Vec<(usize, usize)> {
    assistant_turn_containing(&request.messages, msg_idx)
        .flat_map(|mi| {
            thinking_block_indices(request, mi)
                .into_iter()
                .map(move |ci| (mi, ci))
        })
        .collect()
}

/// The position of the first block in the run of consecutive thinking blocks
/// that contains the block at `(msg_idx, content_idx)`.
///
/// Anthropic validates consecutive thinking blocks as a unit, so the entire run
/// must be kept or stripped together.
/// A run cannot span messages because consecutive assistant messages are always
/// separated by a user message.
fn thinking_run_start(
    request: &types::CreateMessagesRequest,
    (msg_idx, content_idx): (usize, usize),
) -> (usize, usize) {
    let preceding = request
        .messages
        .get(msg_idx)
        .and_then(|message| message.content.0.get(..content_idx))
        .unwrap_or_default();

    let start = preceding
        .iter()
        .rposition(|content| !is_thinking_block(content))
        .map_or(0, |idx| idx + 1);

    (msg_idx, start)
}

/// Every thinking and redacted-thinking block at or after `start`, as
/// `(msg_idx, content_idx)` pairs in request order.
fn thinking_blocks_from(
    request: &types::CreateMessagesRequest,
    start: (usize, usize),
) -> Vec<(usize, usize)> {
    (start.0..request.messages.len())
        .flat_map(|mi| {
            thinking_block_indices(request, mi)
                .into_iter()
                .map(move |ci| (mi, ci))
        })
        .filter(|&block| block >= start)
        .collect()
}

/// Content indices of every thinking and redacted-thinking block in one
/// message, in order.
fn thinking_block_indices(request: &types::CreateMessagesRequest, msg_idx: usize) -> Vec<usize> {
    let Some(message) = request.messages.get(msg_idx) else {
        return vec![];
    };

    message
        .content
        .0
        .iter()
        .enumerate()
        .filter(|(_, content)| is_thinking_block(content))
        .map(|(idx, _)| idx)
        .collect()
}

/// Find the first (oldest) `Thinking` or `RedactedThinking` content block in
/// the request.
/// Used as a fallback when [`parse_signature_error_position`] cannot parse the
/// API error.
fn find_oldest_thinking_block(request: &types::CreateMessagesRequest) -> Option<(usize, usize)> {
    for (i, msg) in request.messages.iter().enumerate() {
        for (j, content) in msg.content.0.iter().enumerate() {
            if is_thinking_block(content) {
                return Some((i, j));
            }
        }
    }

    None
}

/// Identify a thinking block at the given position and return its metadata key
/// and value, without mutating the request.
///
/// Returns `(metadata_key, metadata_value)` for the block, or `None` if the
/// target isn't a thinking block.
fn identify_thinking_block(
    request: &types::CreateMessagesRequest,
    msg_idx: usize,
    content_idx: usize,
) -> Option<(&'static str, String)> {
    thinking_block_metadata(request.messages.get(msg_idx)?.content.0.get(content_idx)?)
}

/// Return the metadata key and value that identify the stored event of the
/// `thinking` or `redacted_thinking` block `content`.
///
/// Returns `None` if `content` is any other kind of block.
fn thinking_block_metadata(content: &types::MessageContent) -> Option<(&'static str, String)> {
    match content {
        types::MessageContent::Thinking(thinking) => Some((
            THINKING_SIGNATURE_KEY,
            thinking.signature.clone().unwrap_or_default(),
        )),
        types::MessageContent::RedactedThinking { data } => {
            Some((REDACTED_THINKING_KEY, data.clone()))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "thinking_repair_tests.rs"]
mod tests;
