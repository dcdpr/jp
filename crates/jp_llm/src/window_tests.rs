use jp_config::{PartialAppConfig, assistant::request::CachePolicy};
use jp_content::Resource;
use jp_conversation::{Compaction, ConversationStream, SummaryPolicy, event::ChatResponse};
use jp_tool::ToolDocs;

use super::*;

fn tool(name: &str, summary: Option<&str>) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        docs: ToolDocs {
            summary: summary.map(str::to_owned),
            ..Default::default()
        },
        parameters: serde_json::json!({ "type": "object", "properties": {} }),
    }
}

#[test]
fn overhead_empty_inputs() {
    assert_eq!(estimate_overhead_chars(None, &[], &[]), 0);
}

#[test]
fn overhead_system_prompt() {
    let prompt = "You are a helpful assistant.";
    let result = estimate_overhead_chars(Some(prompt), &[], &[]);
    assert_eq!(result, prompt.len());
}

#[test]
fn overhead_sections() {
    let section = SectionConfig::default()
        .with_tag("instruction")
        .with_title("Testing")
        .with_content("Do the thing.");
    let rendered_len = section.render().len();

    let result = estimate_overhead_chars(None, &[section], &[]);
    assert_eq!(result, rendered_len);
}

/// A text resource counts toward the request it is attached to, so it is
/// measured, and dropped, with that event.
#[test]
fn a_request_counts_its_text_resources() {
    let mut request = ChatRequest::from("Review this file.");
    request.resources = vec![Resource::text("file:///file.rs", "fn main() {}")];
    let events = ConversationStream::new_test().with_turn(request);

    assert_eq!(
        estimate_chars(&events),
        "Review this file.".len() + "fn main() {}".len()
    );
}

#[test]
fn a_request_does_not_count_its_binary_resources() {
    let mut request = ChatRequest::from("Describe this image.");
    request.resources = vec![Resource::blob(
        "file:///img.png",
        vec![0_u8; 1000],
        "image/png",
    )];
    let events = ConversationStream::new_test().with_turn(request);

    assert_eq!(estimate_chars(&events), "Describe this image.".len());
}

#[test]
fn overhead_tool_definitions() {
    let result = estimate_overhead_chars(None, &[], &[tool("grep_files", Some("Search files."))]);
    // name + description + serialized schema
    assert!(result > "grep_files".len() + "Search files.".len());
}

#[test]
fn overhead_combines_all_sources() {
    let prompt = "Be helpful.";
    let section = SectionConfig::default().with_content("Rule 1.");
    let tool = tool("t", None);

    let combined = estimate_overhead_chars(
        Some(prompt),
        std::slice::from_ref(&section),
        std::slice::from_ref(&tool),
    );

    let sum = estimate_overhead_chars(Some(prompt), &[], &[])
        + estimate_overhead_chars(None, std::slice::from_ref(&section), &[])
        + estimate_overhead_chars(None, &[], std::slice::from_ref(&tool));

    assert_eq!(combined, sum);
}

#[test]
fn budget_subtracts_overhead() {
    let no_overhead = budget_chars(1000, 0);
    let with_overhead = budget_chars(1000, 500);
    assert_eq!(no_overhead - 500, with_overhead);
}

#[test]
fn budget_saturates_at_zero() {
    // Overhead larger than total budget shouldn't underflow.
    assert_eq!(budget_chars(100, 999_999), 0);
}

#[test]
fn target_subtracts_overhead() {
    let no_overhead = target_chars(1000, 0);
    let with_overhead = target_chars(1000, 500);
    assert_eq!(no_overhead - 500, with_overhead);
}

#[test]
fn truncate_no_op_when_within_budget() {
    let mut events = ConversationStream::new_test().with_turn("short");
    let count_before = events.len();
    // Large context window, no overhead => no truncation.
    assert_eq!(truncate_to_fit(&mut events, 100_000, 0), 0);
    assert_eq!(events.len(), count_before);
}

#[test]
fn truncate_triggers_with_overhead() {
    // Build a stream that fits in the raw budget but not after subtracting
    // overhead.
    let mut events = ConversationStream::new_test();
    for i in 0..50 {
        events = events.with_turn(format!("message {i} with some padding text here"));
    }

    let total_chars = estimate_chars(&events);
    let count_before = events.len();

    // Pick a context window where total_chars fits at 90% but not after
    // subtracting a large overhead.
    #[expect(clippy::cast_possible_truncation)]
    let context_window = ((total_chars * 100) / (CHARS_PER_TOKEN * OVERHEAD_FACTOR) + 100) as u32;

    // Without overhead, no truncation.
    let mut no_overhead = events.clone();
    assert_eq!(truncate_to_fit(&mut no_overhead, context_window, 0), 0);
    assert_eq!(no_overhead.len(), count_before);

    // With overhead eating most of the budget, truncation should happen.
    let overhead = budget_chars(context_window, 0) - 100;
    let dropped = truncate_to_fit(&mut events, context_window, overhead);
    assert!(dropped > 0);
    assert!(events.len() < count_before);
}

/// A conversation whose bulk is already covered by a stored summary fits a
/// small window once projected, so nothing is dropped.
///
/// Measuring the raw events instead would both over-estimate the request and
/// destroy the overlay: dropping a prefix invalidates every compaction it
/// touches, handing the provider the raw tail the summary was standing in for.
#[test]
fn truncate_measures_the_projected_stream() {
    let mut events = ConversationStream::new_test();
    for i in 0..50 {
        events = events.with_turn(format!("turn {i}: {}", "x".repeat(1000)));
    }
    events.add_compaction(
        Compaction::new(0, 48).with_summary(SummaryPolicy::generated(
            "A short summary of the first 49 turns.",
        )),
    );

    // ~50k chars raw, but the projection is the summary pair plus the last turn.
    let raw_chars = estimate_chars(&events);
    assert!(
        raw_chars > budget_chars(10_000, 0),
        "fixture must not fit raw"
    );

    assert_eq!(truncate_to_fit(&mut events, 10_000, 0), 0);
    assert!(
        message_texts(&events)
            .iter()
            .any(|t| t == "A short summary of the first 49 turns."),
        "the summary must survive into the fitted stream"
    );
}

/// Assistant message text in the stream, in order.
fn message_texts(events: &ConversationStream) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ChatResponse(ChatResponse::Message { message }) => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// A cutoff that drops every chat request but leaves an assistant response
/// behind cannot form a valid provider message sequence, so every conversation
/// event is dropped.
///
/// The sizes are picked so the drop loop stops right after the request: a
/// 3000-char request against a 1000-token window needs 1600 chars dropped,
/// which the request alone satisfies, leaving the 100-char response as the only
/// survivor.
#[test]
fn truncate_empties_stream_when_no_chat_request_survives() {
    let mut events = ConversationStream::new_test().with_turn("q".repeat(3000));
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("a".repeat(100)))
        .build()
        .unwrap();

    assert_eq!(truncate_to_fit(&mut events, 1000, 0), 2);
    assert_eq!(events.len(), 0);
}

/// Emptying the stream must not take the conversation's configuration with it.
///
/// Callers build the provider request from the stream's effective config, so a
/// delta lost here silently reverts settings the conversation had chosen
/// (`assistant.request.cache`, for one) to their creation-time defaults.
#[test]
fn truncate_keeps_config_deltas_when_the_stream_is_emptied() {
    let mut events = ConversationStream::new_test().with_turn("q".repeat(3000));
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("a".repeat(100)))
        .build()
        .unwrap();

    let mut delta = PartialAppConfig::empty();
    delta.assistant.request.cache = Some(CachePolicy::Off);
    events.add_config_delta(delta);

    assert_eq!(truncate_to_fit(&mut events, 1000, 0), 2);
    assert_eq!(events.len(), 0, "conversation events must be gone");
    assert_eq!(
        events
            .config()
            .expect("merged config")
            .assistant
            .request
            .cache,
        CachePolicy::Off,
        "the config delta must outlive the emptied stream"
    );
}
