use assert_matches::assert_matches;
use jp_conversation::{EventKind, event::ChatResponse};
use serde_json::{Map, Value, json};

use super::*;
use crate::event::{EventPart, ToolCallPart};

#[test]
fn test_accumulates_reasoning_chunks() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Reasoning("Hello ".into()), Map::new());
    builder.handle_part(0, EventPart::Reasoning("world".into()), Map::new());
    let event = builder.handle_flush(0, Map::new()).unwrap();

    assert_matches!(
        &event.kind,
        EventKind::ChatResponse(ChatResponse::Reasoning { reasoning })
            if reasoning == "Hello world"
    );
}

#[test]
fn test_accumulates_message_chunks() {
    let mut builder = EventBuilder::new();

    builder.handle_part(1, EventPart::Message("Hello ".into()), Map::new());
    builder.handle_part(1, EventPart::Message("world".into()), Map::new());
    let event = builder.handle_flush(1, Map::new()).unwrap();

    match &event.kind {
        EventKind::ChatResponse(ChatResponse::Message { message }) => {
            assert_eq!(message, "Hello world");
        }
        _ => panic!("Expected message event"),
    }
}

#[test]
fn test_handles_tool_call() {
    let mut builder = EventBuilder::new();

    builder.handle_part(
        2,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "call_1".into(),
            name: "test_tool".into(),
        }),
        Map::new(),
    );
    let event = builder.handle_flush(2, Map::new()).unwrap();

    let req = event.as_tool_call_request().expect("expected a tool call");
    assert_eq!(req.name, "test_tool");
}

/// A malformed stream can open a tool-call buffer from an argument chunk that
/// arrives before any `Start`, leaving the name empty.
/// Those unnamed buffers must not appear in the diagnostic, where they would
/// render as empty names.
#[test]
fn test_incomplete_tool_calls_skips_unnamed_buffers() {
    let mut builder = EventBuilder::new();

    // A real, named tool call still mid-stream (no flush yet).
    builder.handle_part(
        0,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "call_1".into(),
            name: "fs_modify_file".into(),
        }),
        Map::new(),
    );

    // A malformed buffer: an argument chunk before any `Start`, so its name and
    // id are both empty.
    builder.handle_part(
        1,
        EventPart::ToolCall(ToolCallPart::ArgumentChunk("{}".into())),
        Map::new(),
    );

    assert_eq!(builder.incomplete_tool_calls(), vec![
        "fs_modify_file".to_string()
    ]);
}

#[test]
fn test_merges_multi_part_tool_call() {
    let mut builder = EventBuilder::new();

    // First Part: name + id (from content_block_start)
    builder.handle_part(
        1,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "call_42".into(),
            name: "fs_create_file".into(),
        }),
        Map::new(),
    );

    // Argument chunks
    builder.handle_part(
        1,
        EventPart::ToolCall(ToolCallPart::ArgumentChunk(
            r#"{"path": "src/main.rs", "content": "fn main() {}"}"#.into(),
        )),
        Map::new(),
    );

    let event = builder.handle_flush(1, Map::new()).unwrap();

    let req = event.as_tool_call_request().expect("expected a tool call");
    assert_eq!(req.id, "call_42");
    assert_eq!(req.name, "fs_create_file");
    assert_eq!(req.arguments.len(), 2);
    assert_eq!(req.arguments["path"], "src/main.rs");
    assert_eq!(req.arguments["content"], "fn main() {}");
}

#[test]
fn test_multi_part_tool_call_first_write_wins_for_id_and_name() {
    let mut builder = EventBuilder::new();

    // First Part with id+name
    builder.handle_part(
        0,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "first_id".into(),
            name: "first_name".into(),
        }),
        Map::new(),
    );

    // Second Part with different id+name (should be ignored for id/name)
    builder.handle_part(
        0,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "second_id".into(),
            name: "second_name".into(),
        }),
        Map::new(),
    );

    // Arguments arrive separately
    builder.handle_part(
        0,
        EventPart::ToolCall(ToolCallPart::ArgumentChunk(r#"{"key": "value"}"#.into())),
        Map::new(),
    );

    let event = builder.handle_flush(0, Map::new()).unwrap();

    let req = event.as_tool_call_request().expect("expected a tool call");

    // First non-empty wins
    assert_eq!(req.id, "first_id");
    assert_eq!(req.name, "first_name");
    // Arguments are parsed
    assert_eq!(req.arguments["key"], "value");
}

#[test]
fn test_interleaved_indices() {
    let mut builder = EventBuilder::new();

    // Index 0: Message
    builder.handle_part(0, EventPart::Message("Part 1".into()), Map::new());
    // Index 1: Reasoning
    builder.handle_part(1, EventPart::Reasoning("Reasoning".into()), Map::new());
    // Index 0: Message continues
    builder.handle_part(0, EventPart::Message(" Part 2".into()), Map::new());

    // Flush 1 first
    let event1 = builder.handle_flush(1, Map::new()).unwrap();
    // Flush 0 second
    let event2 = builder.handle_flush(0, Map::new()).unwrap();

    assert_matches!(
        &event1.kind,
        EventKind::ChatResponse(ChatResponse::Reasoning { reasoning })
            if reasoning == "Reasoning"
    );
    assert_matches!(
        &event2.kind,
        EventKind::ChatResponse(ChatResponse::Message { message })
            if message == "Part 1 Part 2"
    );
}

#[test]
fn test_metadata_preserved_on_flush() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Message("Hello".into()), Map::new());

    let mut metadata = Map::new();
    metadata.insert("tokens".to_string(), Value::Number(100.into()));

    let event = builder.handle_flush(0, metadata).unwrap();

    assert_eq!(
        event.metadata.get("tokens"),
        Some(&Value::Number(100.into()))
    );
}

/// Regression test: metadata arriving on individual `Part` events (e.g.
/// Anthropic thinking signatures via `SignatureDelta`) must be preserved
/// through aggregation and appear on the flushed event.
#[test]
fn test_part_metadata_accumulated_through_flush() {
    let mut builder = EventBuilder::new();

    // First part: reasoning content, no metadata.
    builder.handle_part(
        0,
        EventPart::Reasoning("Let me think...".into()),
        Map::new(),
    );

    // Second part: empty reasoning content with signature metadata
    // (simulates Anthropic's SignatureDelta).
    builder.handle_part(
        0,
        EventPart::Reasoning(String::new()),
        Map::from_iter([(
            "anthropic_thinking_signature".to_owned(),
            json!("sig_abc123"),
        )]),
    );

    // Flush with no additional metadata.
    let event = builder.handle_flush(0, Map::new()).unwrap();

    // Content should be accumulated.
    assert_matches!(
        &event.kind,
        EventKind::ChatResponse(ChatResponse::Reasoning { reasoning })
            if reasoning == "Let me think..."
    );

    // Signature metadata from the Part should be present.
    assert_eq!(
        event.metadata.get("anthropic_thinking_signature"),
        Some(&Value::String("sig_abc123".into()))
    );
}

/// Both part metadata and flush metadata should be merged.
#[test]
fn test_part_and_flush_metadata_merged() {
    let mut builder = EventBuilder::new();

    builder.handle_part(
        0,
        EventPart::Reasoning("thinking".into()),
        Map::from_iter([("from_part".to_owned(), json!("part_value"))]),
    );

    let mut flush_metadata = Map::new();
    flush_metadata.insert(
        "from_flush".to_string(),
        Value::String("flush_value".into()),
    );

    let event = builder.handle_flush(0, flush_metadata).unwrap();

    assert_eq!(
        event.metadata.get("from_part"),
        Some(&Value::String("part_value".into()))
    );
    assert_eq!(
        event.metadata.get("from_flush"),
        Some(&Value::String("flush_value".into()))
    );
}

#[test]
fn test_whitespace_only_message_not_persisted() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Message("\n\n".into()), Map::new());
    assert!(builder.handle_flush(0, Map::new()).is_none());
}

#[test]
fn test_ignores_mismatched_event_type() {
    let mut builder = EventBuilder::new();

    // Start with Reasoning
    builder.handle_part(0, EventPart::Reasoning("Thinking...".into()), Map::new());

    // Try to append Message to same index (should be ignored)
    builder.handle_part(0, EventPart::Message("Hello".into()), Map::new());

    let event = builder.handle_flush(0, Map::new()).unwrap();
    assert_matches!(
        &event.kind,
        EventKind::ChatResponse(ChatResponse::Reasoning { reasoning })
            if reasoning == "Thinking..."
    );
}

#[test]
fn test_peek_partial_events_empty() {
    let builder = EventBuilder::new();
    assert!(builder.peek_partial_events().is_empty());
}

#[test]
fn test_peek_partial_events_single_message() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Message("Hello ".into()), Map::new());
    builder.handle_part(0, EventPart::Message("world".into()), Map::new());

    assert_matches!(
        builder.peek_partial_events().as_slice(),
        [ChatResponse::Message { message }] if message == "Hello world"
    );
}

/// Partial reasoning is preserved as a `Reasoning` response, ordered before a
/// later message buffer by stream index.
#[test]
fn test_peek_partial_events_includes_reasoning() {
    let mut builder = EventBuilder::new();

    // Index 0: Reasoning
    builder.handle_part(0, EventPart::Reasoning("Let me think".into()), Map::new());
    // Index 1: Message
    builder.handle_part(1, EventPart::Message("The answer is".into()), Map::new());

    assert_matches!(
        builder.peek_partial_events().as_slice(),
        [
            ChatResponse::Reasoning { reasoning },
            ChatResponse::Message { message },
        ] if reasoning == "Let me think" && message == "The answer is"
    );
}

#[test]
fn test_peek_partial_events_after_partial_flush() {
    let mut builder = EventBuilder::new();

    // Index 0: Reasoning (will be flushed)
    builder.handle_part(0, EventPart::Reasoning("Thinking...".into()), Map::new());
    // Index 1: Message (will remain unflushed)
    builder.handle_part(1, EventPart::Message("Partial answer".into()), Map::new());

    // Flush index 0 only
    builder.handle_flush(0, Map::new());

    // Only index 1 should remain
    assert_matches!(
        builder.peek_partial_events().as_slice(),
        [ChatResponse::Message { message }] if message == "Partial answer"
    );
}

#[test]
fn test_accumulates_structured_chunks() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Structured("{\"name".into()), Map::new());
    builder.handle_part(
        0,
        EventPart::Structured("\": \"Alice\"}".into()),
        Map::new(),
    );
    let event = builder.handle_flush(0, Map::new()).unwrap();

    let resp = event.as_chat_response().unwrap();
    assert_eq!(resp.as_structured_data(), Some(&json!({"name": "Alice"})));
}

#[test]
fn test_structured_malformed_json_falls_back_to_string() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Structured("{\"truncated".into()), Map::new());
    let event = builder.handle_flush(0, Map::new()).unwrap();

    let resp = event.as_chat_response().unwrap();
    assert_eq!(
        resp.as_structured_data(),
        Some(&Value::String("{\"truncated".into()))
    );
}

#[test]
fn test_structured_preserves_metadata() {
    let mut builder = EventBuilder::new();

    builder.handle_part(
        0,
        EventPart::Structured("{}".into()),
        Map::from_iter([("provider".to_owned(), json!("anthropic"))]),
    );

    let mut flush_meta = Map::new();
    flush_meta.insert("tokens".into(), json!(42));
    let event = builder.handle_flush(0, flush_meta).unwrap();

    assert_eq!(
        event.metadata.get("provider"),
        Some(&Value::String("anthropic".into()))
    );
    assert_eq!(event.metadata.get("tokens"), Some(&json!(42)));
}

#[test]
fn test_structured_not_included_in_peek_partial_events() {
    let mut builder = EventBuilder::new();

    builder.handle_part(0, EventPart::Structured("{\"partial".into()), Map::new());

    // Structured buffers are not a usable resume point.
    assert!(builder.peek_partial_events().is_empty());
}

/// Drain emits buffered text for `Reasoning`/`Message`/`Structured` so partial
/// output isn't lost on stream end, but it MUST drop tool-call buffers — those
/// only reach drain if the explicit `Flush` (Anthropic `ContentBlockStop`)
/// never arrived, which means the tool call is structurally incomplete.
/// Persisting it would create an orphaned `tool_use` block that providers
/// reject on the next request.
#[test]
fn drain_drops_incomplete_tool_call_but_keeps_partial_text() {
    let mut builder = EventBuilder::new();

    // A tool call that received Start but no ArgumentChunk and no Flush.
    builder.handle_part(
        0,
        EventPart::ToolCall(ToolCallPart::Start {
            id: "toolu_incomplete".into(),
            name: "some_tool".into(),
        }),
        Map::new(),
    );

    // A reasoning buffer that's also unflushed — partial reasoning that
    // should be preserved.
    builder.handle_part(1, EventPart::Reasoning("thinking…".into()), Map::new());

    // A message buffer with partial content — should be preserved.
    builder.handle_part(2, EventPart::Message("halfway through".into()), Map::new());

    let drained = builder.drain();

    // Tool call dropped, text preserved.
    assert_eq!(drained.len(), 2, "expected 2 events, got {drained:?}");
    assert!(
        drained.iter().all(|e| e.as_tool_call_request().is_none()),
        "drain must not emit tool-call requests for unflushed buffers",
    );

    // The reasoning buffer is at index 1 and the message at index 2, so index
    // order puts reasoning first.
    let kinds: Vec<_> = drained.iter().map(|e| &e.kind).collect();
    assert!(matches!(kinds.as_slice(), [
        EventKind::ChatResponse(ChatResponse::Reasoning { .. }),
        EventKind::ChatResponse(ChatResponse::Message { .. }),
    ]));
}

/// `drain` yields the buffers it flushes in stream-index order, as
/// `peek_partial_events` does: every caller either appends the result to a
/// conversation stream or concatenates the text, so the order is the content.
///
/// Eight buffers rather than two, because `buffers` is a `HashMap`: a two-key
/// walk lands in ascending order half the time, and a test built on two would
/// pass without the sort on most runs.
#[test]
fn drain_returns_buffers_in_index_order() {
    let mut builder = EventBuilder::new();

    for index in 0..8 {
        builder.handle_part(index, EventPart::Message(index.to_string()), Map::new());
    }

    let text: String = builder
        .drain()
        .into_iter()
        .filter_map(|event| match event.kind {
            EventKind::ChatResponse(ChatResponse::Message { message }) => Some(message),
            _ => None,
        })
        .collect();

    assert_eq!(text, "01234567");
}

#[test]
fn test_structured_array_response() {
    let mut builder = EventBuilder::new();

    builder.handle_part(
        0,
        EventPart::Structured("[\"title one\",\"title two\"]".into()),
        Map::new(),
    );
    let event = builder.handle_flush(0, Map::new()).unwrap();

    let resp = event.as_chat_response().unwrap();
    assert_eq!(
        resp.as_structured_data(),
        Some(&json!(["title one", "title two"]))
    );
}
