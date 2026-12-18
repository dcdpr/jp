use async_anthropic::types::{self, MessageRole};

use super::{
    ThinkingRejection, build_thinking_patches, classify_thinking_rejection,
    find_oldest_thinking_block, identify_thinking_block, parse_signature_error_position,
    resolve_turn_position, thinking_repair,
};
use crate::{
    error::StreamError,
    event::{EventMatcher, EventPatch, PatchAction},
};

/// Classify `error` and build repair patches for `request`.
fn patches_for(
    request: &types::CreateMessagesRequest,
    error: &StreamError,
) -> Option<Vec<EventPatch>> {
    let rejection = classify_thinking_rejection(error).expect("a thinking-block rejection");
    build_thinking_patches(request, error, rejection)
}

fn patch_targets(patches: &[EventPatch]) -> Vec<(&str, &str)> {
    patches
        .iter()
        .map(|patch| {
            let EventMatcher::MetadataValue { key, value } = &patch.matcher;
            (key.as_str(), value.as_str())
        })
        .collect()
}

fn make_thinking(text: &str, sig: &str) -> types::MessageContent {
    types::MessageContent::Thinking(types::Thinking {
        thinking: text.to_owned(),
        signature: Some(sig.to_owned()),
    })
}

fn make_redacted(data: &str) -> types::MessageContent {
    types::MessageContent::RedactedThinking {
        data: data.to_owned(),
    }
}

fn make_text(text: &str) -> types::MessageContent {
    types::MessageContent::Text(text.into())
}

fn msg(role: MessageRole, content: Vec<types::MessageContent>) -> types::Message {
    types::Message {
        role,
        content: types::MessageContentList(content),
    }
}

fn request(messages: Vec<types::Message>) -> types::CreateMessagesRequest {
    types::CreateMessagesRequestBuilder::default()
        .model("claude-test")
        .messages(messages)
        .build()
        .unwrap()
}

fn make_tool_use(id: &str) -> types::MessageContent {
    types::MessageContent::ToolUse(types::ToolUse {
        id: id.to_owned(),
        name: "tool".to_owned(),
        input: serde_json::Value::Null,
        cache_control: None,
    })
}

fn make_tool_result(id: &str) -> types::MessageContent {
    types::MessageContent::ToolResult(types::ToolResult {
        tool_use_id: id.to_owned(),
        content: Some("ok".to_owned()),
        is_error: false,
        cache_control: None,
    })
}

#[test]
fn parse_exact_position() {
    let msg = "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
               `thinking` block";
    assert_eq!(parse_signature_error_position(msg), Some((1, 0)));
}

#[test]
fn parse_larger_indices() {
    let msg = "api error: invalid_request_error: messages.12.content.3: Invalid `signature` in \
               `thinking` block";
    assert_eq!(parse_signature_error_position(msg), Some((12, 3)));
}

#[test]
fn parse_returns_none_for_unrelated_error() {
    assert_eq!(
        parse_signature_error_position("api error: rate_limit_error: too many requests"),
        None
    );
}

#[test]
fn parse_returns_none_for_missing_content() {
    assert_eq!(
        parse_signature_error_position("messages.1: something else"),
        None
    );
}

#[test]
fn detects_signature_error() {
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
         `thinking` block",
    );
    assert_eq!(
        classify_thinking_rejection(&error),
        Some(ThinkingRejection::InvalidSignature)
    );
}

#[test]
fn detects_unmodifiable_thinking_error() {
    let error = StreamError::other(
        "api error: invalid_request_error: messages.9.content.89: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified. These \
         blocks must remain as they were in the original response.",
    );
    assert_eq!(
        classify_thinking_rejection(&error),
        Some(ThinkingRejection::UnmodifiableTurn)
    );
}

#[test]
fn ignores_unrelated_errors() {
    let error = StreamError::other("api error: rate_limit_error: too many requests");
    assert_eq!(classify_thinking_rejection(&error), None);
}

#[test]
fn ignores_retryable_errors() {
    let error = StreamError::transient("server error with signature and thinking");
    assert_eq!(classify_thinking_rejection(&error), None);
}

#[test]
fn finds_first_thinking_block() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_text("preamble"),
            make_thinking("deep thought", "sig_1"),
        ]),
        msg(MessageRole::Assistant, vec![make_thinking(
            "later thought",
            "sig_2",
        )]),
    ]);

    assert_eq!(find_oldest_thinking_block(&request), Some((1, 1)));
}

#[test]
fn finds_redacted_before_thinking_if_older() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("secret"),
            make_thinking("visible", "sig"),
        ]),
    ]);

    // RedactedThinking at (1, 0) comes before Thinking at (1, 1)
    assert_eq!(find_oldest_thinking_block(&request), Some((1, 0)));
}

#[test]
fn returns_none_without_thinking() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![make_text("world")]),
    ]);

    assert_eq!(find_oldest_thinking_block(&request), None);
}

#[test]
fn identifies_thinking_block() {
    let request = request(vec![msg(MessageRole::Assistant, vec![
        make_thinking("my reasoning", "sig_old"),
        make_text("my answer"),
    ])]);

    let result = identify_thinking_block(&request, 0, 0);
    assert_eq!(
        result.as_ref().map(|(k, v)| (*k, v.as_str())),
        Some(("anthropic_thinking_signature", "sig_old"))
    );
}

#[test]
fn identifies_redacted_block() {
    let request = request(vec![msg(MessageRole::Assistant, vec![
        make_redacted("encrypted"),
        make_text("visible"),
    ])]);

    let result = identify_thinking_block(&request, 0, 0);
    assert_eq!(
        result.as_ref().map(|(k, v)| (*k, v.as_str())),
        Some(("anthropic_redacted_thinking", "encrypted"))
    );
}

#[test]
fn identify_out_of_bounds_is_none() {
    let request = request(vec![msg(MessageRole::Assistant, vec![make_thinking(
        "thought", "sig",
    )])]);

    assert!(identify_thinking_block(&request, 99, 0).is_none());
    assert!(identify_thinking_block(&request, 0, 99).is_none());
}

#[test]
fn identify_non_thinking_is_none() {
    let request = request(vec![msg(MessageRole::Assistant, vec![make_text(
        "just text",
    )])]);

    assert!(identify_thinking_block(&request, 0, 0).is_none());
}

#[test]
fn build_patches_from_position_in_error() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("thought", "sig_bad"),
            make_text("response"),
        ]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
         `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
        key: "anthropic_thinking_signature".to_owned(),
        value: "sig_bad".to_owned(),
    });
    assert_eq!(
        patches[0].action,
        PatchAction::RemoveMetadata("anthropic_thinking_signature".to_owned())
    );
}

#[test]
fn build_patches_falls_back_to_oldest() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("thought", "sig_oldest"),
            make_text("response"),
        ]),
    ]);

    // Unparsable position in error, falls back to oldest thinking block.
    let error = StreamError::other(
        "api error: invalid_request_error: Invalid `signature` in `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
        key: "anthropic_thinking_signature".to_owned(),
        value: "sig_oldest".to_owned(),
    });
}

#[test]
fn build_patches_none_without_thinking() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![make_text("world")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
         `thinking` block",
    );

    assert!(patches_for(&request, &error).is_none());
}

/// Anthropic's unmodifiable-blocks message concerns the latest assistant turn
/// by definition, so a rejection carrying no `messages.N.content.M` still
/// identifies where to repair.
///
/// Reaching past that turn cannot satisfy the complaint and costs a valid
/// signature per attempt.
#[test]
fn unmodifiable_error_without_a_position_downgrades_the_final_turn() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("early", "sig_early"),
            make_text("answer"),
        ]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_thinking("t1", "sig_1"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: `thinking` or `redacted_thinking` blocks in the latest \
         assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_thinking_signature", "sig_1"),
    ]);
}

/// A position that parses but does not resolve is no better than none, so it
/// takes the same turn-scoped path.
#[test]
fn unmodifiable_error_with_an_unresolvable_position_downgrades_the_final_turn() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![make_thinking(
            "early",
            "sig_early",
        )]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![make_thinking("t1", "sig_1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.999: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [(
        "anthropic_thinking_signature",
        "sig_1"
    )]);
}

/// A stale signature can sit anywhere, so a position-less rejection of that
/// kind still starts at the oldest block and walks forward over rounds.
#[test]
fn signature_error_without_a_position_falls_back_to_the_oldest_block() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![make_thinking(
            "early",
            "sig_early",
        )]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![make_thinking("t1", "sig_1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: Invalid `signature` in `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [(
        "anthropic_thinking_signature",
        "sig_early"
    )]);
}

/// A tool-use loop whose newest assistant message interleaves redacted and
/// signed thinking blocks before its tool call, and which ends with the
/// matching tool result.
///
/// Turn 1 spans messages 1 through 4, flattening to: `[thinking(0),
/// tool_use(1), tool_result(2), r0(3), r1(4), sig_3(5), r2(6), sig_5(7),
/// tool_use(8), tool_result(9)]`
fn interleaved_thinking_conversation() -> Vec<types::Message> {
    vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("early", "sig_early"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_redacted("r1"),
            make_thinking("t3", "sig_3"),
            make_redacted("r2"),
            make_thinking("t5", "sig_5"),
            make_tool_use("tu2"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu2")]),
    ]
}

/// Anthropic requires a turn to carry its thinking blocks back intact, so
/// stripping only the block named in the error is rejected on the next request
/// with `cannot be modified`.
///
/// The turn spans several messages, and every thinking block across all of them
/// is stripped, including `sig_early` in the turn's first message (two messages
/// before the one the error names).
#[test]
fn rejected_block_downgrades_every_thinking_block_in_its_turn() {
    let request = request(interleaved_thinking_conversation());

    // Flat index 5 is the first signed block in the newest assistant
    // message.
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.5: Invalid `signature` in \
         `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "sig_early"),
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_redacted_thinking", "r1"),
        ("anthropic_thinking_signature", "sig_3"),
        ("anthropic_redacted_thinking", "r2"),
        ("anthropic_thinking_signature", "sig_5"),
    ]);
}

/// The rejected block often sits in the middle of the final turn rather than in
/// its last assistant message: Anthropic reports a position in the turn, and
/// the trailing assistant message has already had its thinking dropped by
/// [`continue_trailing_assistant`].
/// Every thinking block in the named message still has to go.
///
/// [`continue_trailing_assistant`]: super::super::continuation::continue_trailing_assistant
#[test]
fn mid_turn_message_downgrades_every_thinking_block() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_thinking("t1", "sig_1"),
            make_redacted("r2"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
        // The trailing assistant message carries no native thinking.
        msg(MessageRole::Assistant, vec![make_text("answer")]),
    ]);

    // Flat index 1 is the signed block in messages[1], which is in the final
    // turn but is not its last assistant message.
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.1: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_thinking_signature", "sig_1"),
        ("anthropic_redacted_thinking", "r2"),
    ]);
}

/// A fresh user prompt opens a new turn without an assistant reply yet, but
/// Anthropic still calls the preceding assistant turn "the latest assistant
/// message".
/// A wedged turn must therefore be repaired on the first request of the next
/// turn, before any tool call has run.
#[test]
fn new_prompt_after_wedged_turn_downgrades_every_thinking_block() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first prompt")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_thinking("t1", "sig_1"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
        msg(MessageRole::Assistant, vec![make_text("answer")]),
        msg(MessageRole::User, vec![make_text("second prompt")]),
    ]);

    // Turn 1 spans messages 1 through 3; flat index 1 is the signed block in
    // messages[1].
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.1: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_thinking_signature", "sig_1"),
    ]);
}

/// Models that retain prior turns' thinking validate those turns too, so a
/// rejection naming an older turn gets the same whole-turn downgrade as one
/// naming the newest.
///
/// Turns other than the named one keep their reasoning native: `sig_2` in the
/// following turn is untouched.
#[test]
fn earlier_turn_downgrades_every_block_in_that_turn_only() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t0", "sig_0"),
            make_thinking("t1", "sig_1"),
            make_text("answer"),
        ]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![make_thinking("t2", "sig_2")]),
    ]);

    // Turn 1 is messages[1], two turns back from the final one.
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.1: Invalid `signature` in \
         `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "sig_0"),
        ("anthropic_thinking_signature", "sig_1"),
    ]);
}

/// A position can parse and resolve, yet land in a turn carrying no native
/// thinking when our turn model disagrees with the API's.
/// The repair falls back to a turn that carries thinking and strips every
/// thinking block in it, avoiding a partial strip that the API would reject.
#[test]
fn position_resolving_into_a_thinkingless_turn_still_downgrades_a_whole_turn() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        // Turn 1: resolvable, but text only.
        msg(MessageRole::Assistant, vec![make_text("plain answer")]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t_a", "sig_a"),
            make_thinking("t_b", "sig_b"),
            make_text("answer"),
        ]),
    ]);

    // Flat index 0 of turn 1 is the text block in messages[1].
    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.0: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "sig_a"),
        ("anthropic_thinking_signature", "sig_b"),
    ]);
}

/// A conversation left half-downgraded by an earlier one-block-at-a-time repair
/// is unsendable: the message holds native thinking blocks next to the
/// `<think>` text that replaced its siblings.
/// The remaining native blocks all have to go.
#[test]
fn unmodifiable_error_heals_a_half_downgraded_message() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("hello")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_text("<think>\nt3\n</think>\n\n"),
            make_redacted("r1"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.0: `thinking` or \
         `redacted_thinking` blocks in the latest assistant message cannot be modified.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_redacted_thinking", "r1"),
    ]);
}

/// Reproduce the exact message structure from the user's failing request: two
/// assistant turns with tool-use loops, separated by a user message.
fn tool_use_conversation() -> Vec<types::Message> {
    vec![
        // Turn 0: user
        msg(MessageRole::User, vec![make_text("hello")]),
        // Turn 1: assistant (tool-use loop spanning messages 1-7)
        msg(MessageRole::Assistant, vec![
            make_thinking("t1", "s1"),
            make_text("resp1"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t2", "s2"),
            make_tool_use("tu2"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu2")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t3", "s3"),
            make_tool_use("tu3"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu3")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t4", "s4"),
            make_text("final1"),
        ]),
        // Turn 2: user
        msg(MessageRole::User, vec![make_text("follow up")]),
        // Turn 3: assistant (tool-use loop spanning messages 9-13)
        msg(MessageRole::Assistant, vec![
            make_thinking("t5", "s5"),
            make_text("resp2"),
            make_tool_use("tu4"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu4")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t6", "s6"),
            make_text("resp3"),
            make_tool_use("tu5"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu5")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("t7", "s7"),
            make_text("final2"),
        ]),
        // Turn 4: user
        msg(MessageRole::User, vec![make_text("last question")]),
    ]
}

#[test]
fn resolve_turn1_thinking_blocks() {
    let msgs = tool_use_conversation();

    // Turn 1 flattened: [Thinking(0), Text(1), ToolUse(2), ToolResult(3),
    //   Thinking(4), ToolUse(5), ToolResult(6), Thinking(7), ToolUse(8),
    //   ToolResult(9), Thinking(10), Text(11)]
    assert_eq!(resolve_turn_position(&msgs, 1, 0), Some((1, 0))); // t1
    assert_eq!(resolve_turn_position(&msgs, 1, 4), Some((3, 0))); // t2
    assert_eq!(resolve_turn_position(&msgs, 1, 7), Some((5, 0))); // t3
    assert_eq!(resolve_turn_position(&msgs, 1, 10), Some((7, 0))); // t4
}

#[test]
fn resolve_turn3_thinking_blocks() {
    let msgs = tool_use_conversation();

    // Turn 3 flattened: [Thinking(0), Text(1), ToolUse(2), ToolResult(3),
    //   Thinking(4), Text(5), ToolUse(6), ToolResult(7), Thinking(8),
    //   Text(9)]
    assert_eq!(resolve_turn_position(&msgs, 3, 0), Some((9, 0))); // t5
    assert_eq!(resolve_turn_position(&msgs, 3, 4), Some((11, 0))); // t6
    assert_eq!(resolve_turn_position(&msgs, 3, 8), Some((13, 0))); // t7
}

#[test]
fn resolve_user_turn() {
    let msgs = tool_use_conversation();

    // Turn 0 is a single user message.
    assert_eq!(resolve_turn_position(&msgs, 0, 0), Some((0, 0)));
    assert_eq!(resolve_turn_position(&msgs, 0, 1), None);
}

#[test]
fn resolve_out_of_bounds() {
    let msgs = tool_use_conversation();

    assert_eq!(resolve_turn_position(&msgs, 99, 0), None);
    assert_eq!(resolve_turn_position(&msgs, 1, 999), None);
}

/// Message shape of the request that failed in the field, as `(kind,
/// block_count)` per message: `p` a user prompt, `u` a user tool result, `a` an
/// assistant message.
///
/// Only roles and block counts drive [`resolve_turn_position`], so blocks are
/// placeholders everywhere except the final assistant message, which carries
/// the real interleaving of redacted and signed thinking.
/// The five prompts at messages 0, 26, 30, 34 and 36 are what make the closing
/// tool-use loop Anthropic's turn 9.
#[rustfmt::skip]
const INCIDENT_SHAPE: &[(char, usize)] = &[
    ('p',11), ('a',4), ('u',2), ('a',3), ('u',2), ('a',3), // 0
    ('u',2),  ('a',2), ('u',1), ('a',2), ('u',1), ('a',1), // 6
    ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 12
    ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 18
    ('u',1),  ('a',2), ('p',1), ('a',4), ('u',2), ('a',2), // 24
    ('p',1),  ('a',4), ('u',2), ('a',1), ('p',1), ('a',1), // 30
    ('p',1),  ('a',4), ('u',2), ('a',2), ('u',1), ('a',1), // 36
    ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 42
    ('u',1),  ('a',3), ('u',1), ('a',2), ('u',1), ('a',1), // 48
    ('u',1),  ('a',2), ('u',1), ('a',2), ('u',1), ('a',2), // 54
    ('u',1),  ('a',1), ('u',1), ('a',1), ('u',1), ('a',2), // 60
    ('u',1),  ('a',2), ('u',1), ('a',1), ('u',1), ('a',2), // 66
    ('u',1),  ('a',1), ('u',1), ('a',2), ('u',1), ('a',1), // 72
    ('u',1),  ('a',2), ('u',1), ('a',1), ('u',1), ('a',1), // 78
    ('u',1),  ('a',1), ('u',1), ('a',1), ('u',1), ('a',2), // 84
    ('u',1),  ('a',1), ('u',1), ('a',3), ('u',1), ('a',2), // 90
    ('u',1),  ('a',9), ('u',1),                            // 96
];

/// The newest assistant message of [`INCIDENT_SHAPE`], at index 97: three
/// redacted blocks, then signed thinking alternating with redacted, then the
/// tool call.
fn incident_newest_message() -> types::Message {
    msg(MessageRole::Assistant, vec![
        make_redacted("r0"),
        make_redacted("r1"),
        make_redacted("r2"),
        make_thinking("t3", "sig_3"),
        make_redacted("r4"),
        make_thinking("t5", "sig_5"),
        make_redacted("r6"),
        make_thinking("t7", "sig_7"),
        make_tool_use("tu"),
    ])
}

fn incident_messages() -> Vec<types::Message> {
    INCIDENT_SHAPE
        .iter()
        .enumerate()
        .map(|(idx, &(kind, count))| {
            if idx == 97 {
                return incident_newest_message();
            }

            let blocks = (0..count)
                .map(|_| match kind {
                    'u' => make_tool_result("tu"),
                    _ => make_text("filler"),
                })
                .collect();

            let role = if kind == 'a' {
                MessageRole::Assistant
            } else {
                MessageRole::User
            };

            msg(role, blocks)
        })
        .collect()
}

/// Only a user message that isn't purely tool results opens a new turn, so the
/// five prompts in the recorded request produce ten turns rather than one turn
/// per request/response pair.
#[test]
fn incident_turn_boundaries_follow_user_prompts() {
    let msgs = incident_messages();
    assert_eq!(msgs.len(), 99);

    assert_eq!(resolve_turn_position(&msgs, 0, 0), Some((0, 0)));
    assert_eq!(resolve_turn_position(&msgs, 2, 0), Some((26, 0)));
    assert_eq!(resolve_turn_position(&msgs, 4, 0), Some((30, 0)));
    assert_eq!(resolve_turn_position(&msgs, 6, 0), Some((34, 0)));
    assert_eq!(resolve_turn_position(&msgs, 8, 0), Some((36, 0)));
    assert_eq!(resolve_turn_position(&msgs, 9, 0), Some((37, 0)));
}

/// Every position Anthropic named across the four failed requests, mapped
/// against the recorded message shape.
///
/// Turn 9 spans messages 37 to 98, and messages 37 to 96 contribute 85 blocks,
/// so the newest assistant message begins at flat index 85.
#[test]
fn incident_positions_resolve_to_the_blocks_the_api_named() {
    let msgs = incident_messages();

    // The three signed thinking blocks, rejected one per request.
    assert_eq!(resolve_turn_position(&msgs, 9, 88), Some((97, 3)));
    assert_eq!(resolve_turn_position(&msgs, 9, 90), Some((97, 5)));
    assert_eq!(resolve_turn_position(&msgs, 9, 92), Some((97, 7)));

    // `messages.9.content.89` from the final rejection is a redacted block:
    // by then every signed block had already been rewritten as text.
    assert_eq!(resolve_turn_position(&msgs, 9, 89), Some((97, 4)));

    // Message boundaries either side of the thinking blocks.
    assert_eq!(resolve_turn_position(&msgs, 9, 85), Some((97, 0)));
    assert_eq!(resolve_turn_position(&msgs, 9, 93), Some((97, 8)));
    assert_eq!(resolve_turn_position(&msgs, 9, 94), Some((98, 0)));
}

/// End to end on the recorded request: one round strips all eight thinking
/// blocks from the newest assistant message, leaving text and tool use.
///
/// The field failure took three rounds, one signed block each, and each round
/// left the message in the half-rewritten state the API rejects.
#[test]
fn incident_request_downgrades_the_whole_newest_message() {
    let request = request(incident_messages());

    let error = StreamError::other(
        "api error: invalid_request_error: messages.9.content.88: Invalid `signature` in \
         `thinking` block",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_redacted_thinking", "r1"),
        ("anthropic_redacted_thinking", "r2"),
        ("anthropic_thinking_signature", "sig_3"),
        ("anthropic_redacted_thinking", "r4"),
        ("anthropic_thinking_signature", "sig_5"),
        ("anthropic_redacted_thinking", "r6"),
        ("anthropic_thinking_signature", "sig_7"),
    ]);
}

#[test]
fn resolve_non_thinking_blocks() {
    let msgs = tool_use_conversation();

    // Turn 1, flat index 1 = Text block in messages[1]
    assert_eq!(resolve_turn_position(&msgs, 1, 1), Some((1, 1)));
    // Turn 1, flat index 2 = ToolUse in messages[1]
    assert_eq!(resolve_turn_position(&msgs, 1, 2), Some((1, 2)));
    // Turn 1, flat index 3 = ToolResult in messages[2]
    assert_eq!(resolve_turn_position(&msgs, 1, 3), Some((2, 0)));
}

/// Message shape of a request Claude Fable 5.2 rejected for a prefix mismatch,
/// as `(role, blocks)` per message.
///
/// Roles are `u` and `a`.
/// Blocks are `x` for text or a document, `c` for a tool call, `r` for a tool
/// result, and `t` for signed thinking.
/// The six assistant turns start at messages 1, 29, 37, 71, 75 and 89, and only
/// the last two carry thinking.
#[rustfmt::skip]
const PREFIX_MISMATCH_SHAPE: &[(char, &str)] = &[
    ('u',"xxxxxxx"), ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 0
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 6
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 12
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 18
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"x"),  ('u',"x"), ('a',"c"),   // 24
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"x"),   // 30
    ('u',"x"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 36
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 42
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 48
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 54
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 60
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"x"),  ('u',"x"), ('a',"c"),   // 66
    ('u',"r"),       ('a',"x"),  ('u',"x"), ('a',"tc"), ('u',"r"), ('a',"tc"),  // 72
    ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"tc"),  // 78
    ('u',"r"),       ('a',"tc"), ('u',"r"), ('a',"tx"), ('u',"x"), ('a',"tcc"), // 84
    ('u',"rr"),      ('a',"tc"), ('u',"r"), ('a',"tx"), ('u',"x"),              // 90
];

/// The rejection the API returned for [`PREFIX_MISMATCH_SHAPE`].
const PREFIX_MISMATCH_ERROR: &str =
    "api error: invalid_request_error: messages.89.content.0: Invalid `signature` in `thinking` \
     block. The block is bound to a different conversation. Remove the block, or set \
     `thinking.block_binding.prefix_mismatch_behavior` to \"drop_block\". That setting requires \
     the `thinking-binding-controls-2026-08-01` value in the `anthropic-beta` header. A message \
     older than `messages.0.content.2` differs from when this block was created.";

/// Messages for [`PREFIX_MISMATCH_SHAPE`], with each thinking block signed
/// `sig_<message index>`.
fn prefix_mismatch_messages() -> Vec<types::Message> {
    PREFIX_MISMATCH_SHAPE
        .iter()
        .enumerate()
        .map(|(idx, &(role, blocks))| {
            let content = blocks
                .chars()
                .map(|kind| match kind {
                    't' => make_thinking("thought", &format!("sig_{idx}")),
                    'c' => make_tool_use("tu"),
                    'r' => make_tool_result("tu"),
                    _ => make_text("filler"),
                })
                .collect();

            let role = if role == 'a' {
                MessageRole::Assistant
            } else {
                MessageRole::User
            };

            msg(role, content)
        })
        .collect()
}

#[test]
fn detects_prefix_mismatch_error() {
    let error = StreamError::other(PREFIX_MISMATCH_ERROR);
    assert_eq!(
        classify_thinking_rejection(&error),
        Some(ThinkingRejection::PrefixMismatch)
    );
}

/// A prefix mismatch names the first invalid block by its index in the
/// `messages` array, and the thinking blocks after it are invalid too.
///
/// The five blocks of the turn at messages 75 to 87 precede the named block and
/// keep their signatures.
#[test]
fn prefix_mismatch_strips_the_named_block_and_every_later_one() {
    let request = request(prefix_mismatch_messages());
    assert_eq!(request.messages.len(), 95);

    let error = StreamError::other(PREFIX_MISMATCH_ERROR);

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "sig_89"),
        ("anthropic_thinking_signature", "sig_91"),
        ("anthropic_thinking_signature", "sig_93"),
    ]);
}

/// The notice reports the total number of stripped blocks, which for a prefix
/// mismatch can exceed the single block named by the API.
#[test]
fn prefix_mismatch_repair_tells_the_user_what_is_dropped() {
    let request = request(prefix_mismatch_messages());
    let error = StreamError::other(PREFIX_MISMATCH_ERROR);

    let (notice, patches) = thinking_repair(&request, &error).unwrap();

    assert_eq!(patches.len(), 3);
    assert_eq!(
        notice,
        "Anthropic rejected earlier reasoning because the conversation before it changed. \
         Retrying without 3 reasoning blocks; later requests omit that reasoning too, and the \
         model may redo it."
    );
}

#[test]
fn unmodifiable_turn_repair_tells_the_user_what_is_dropped() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_thinking("t1", "sig_1"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: `thinking` or `redacted_thinking` blocks in the latest \
         assistant message cannot be modified.",
    );

    let (notice, patches) = thinking_repair(&request, &error).unwrap();

    assert_eq!(patches.len(), 2);
    assert_eq!(
        notice,
        "Anthropic rejected earlier reasoning because it no longer matches the original response. \
         Retrying without 2 reasoning blocks; later requests omit that reasoning too, and the \
         model may redo it."
    );
}

/// `messages.3` is the fourth message of the request, whose first block is
/// `s2`.
/// As a logical-turn index, 3 would name the turn at message 9 and leave `s2`
/// to `s4` in the request.
#[test]
fn prefix_mismatch_position_is_an_array_index() {
    let request = request(tool_use_conversation());

    let error = StreamError::other(
        "api error: invalid_request_error: messages.3.content.0: Invalid `signature` in \
         `thinking` block. The block is bound to a different conversation.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "s2"),
        ("anthropic_thinking_signature", "s3"),
        ("anthropic_thinking_signature", "s4"),
        ("anthropic_thinking_signature", "s5"),
        ("anthropic_thinking_signature", "s6"),
        ("anthropic_thinking_signature", "s7"),
    ]);
}

/// With no position, no block is known to be valid, so every thinking block is
/// stripped in one patch set and the repair takes one round.
#[test]
fn prefix_mismatch_without_a_position_strips_every_thinking_block() {
    let request = request(tool_use_conversation());

    let error = StreamError::other(
        "api error: invalid_request_error: Invalid `signature` in `thinking` block. The block is \
         bound to a different conversation.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "s1"),
        ("anthropic_thinking_signature", "s2"),
        ("anthropic_thinking_signature", "s3"),
        ("anthropic_thinking_signature", "s4"),
        ("anthropic_thinking_signature", "s5"),
        ("anthropic_thinking_signature", "s6"),
        ("anthropic_thinking_signature", "s7"),
    ]);
}

/// `messages.1.content.1` is a text block, so the position does not identify a
/// thinking block and is treated as unusable.
#[test]
fn prefix_mismatch_naming_a_non_thinking_block_strips_every_thinking_block() {
    let request = request(tool_use_conversation());

    let error = StreamError::other(
        "api error: invalid_request_error: messages.1.content.1: Invalid `signature` in \
         `thinking` block. The block is bound to a different conversation.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_thinking_signature", "s1"),
        ("anthropic_thinking_signature", "s2"),
        ("anthropic_thinking_signature", "s3"),
        ("anthropic_thinking_signature", "s4"),
        ("anthropic_thinking_signature", "s5"),
        ("anthropic_thinking_signature", "s6"),
        ("anthropic_thinking_signature", "s7"),
    ]);
}

/// Consecutive thinking blocks are validated as a unit, so a position inside a
/// run strips the entire run.
///
/// `messages.3.content.1` names `sig_a`, which immediately follows `r0`.
/// Both `r0` and `sig_a` are stripped, while `sig_early` in the earlier turn is
/// preserved.
#[test]
fn prefix_mismatch_inside_a_thinking_run_strips_the_whole_run() {
    let request = request(vec![
        msg(MessageRole::User, vec![make_text("first")]),
        msg(MessageRole::Assistant, vec![
            make_thinking("early", "sig_early"),
            make_text("answer"),
        ]),
        msg(MessageRole::User, vec![make_text("second")]),
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_thinking("t_a", "sig_a"),
            make_tool_use("tu1"),
        ]),
        msg(MessageRole::User, vec![make_tool_result("tu1")]),
    ]);

    let error = StreamError::other(
        "api error: invalid_request_error: messages.3.content.1: Invalid `signature` in \
         `thinking` block. The block is bound to a different conversation.",
    );

    let patches = patches_for(&request, &error).unwrap();

    assert_eq!(patch_targets(&patches), [
        ("anthropic_redacted_thinking", "r0"),
        ("anthropic_thinking_signature", "sig_a"),
    ]);
}
