use serde_json::json;

use super::*;

/// A chunk carrying content parses and is handed back.
#[test]
fn parse_chunk_accepts_an_ordinary_chunk() {
    let data = r#"{"choices":[{"delta":{"content":"hi"},"index":0}]}"#;

    let chunk = parse_chunk(data, "test").expect("chunk with choices is kept");

    assert_eq!(chunk.choices.len(), 1);
    assert_eq!(chunk.choices[0].delta.content.as_deref(), Some("hi"));
}

#[test]
fn parse_chunk_drops_a_malformed_payload() {
    assert!(parse_chunk("{not json", "test").is_none());
}

/// A chunk with no choices yields no events, so there is nothing to hand back.
///
/// This is the benign shape: a server that reports usage in its own chunk sends
/// one, and it is not worth a warning.
#[test]
fn parse_chunk_drops_a_chunk_without_choices() {
    let data = r#"{"choices":[],"usage":{"total_tokens":7}}"#;

    assert!(parse_chunk(data, "test").is_none());
}

/// llama.cpp opens every stream with a role-only delta, and repeats it on each
/// progress update.
/// It carries a choice, but nothing a handler can emit.
#[test]
fn parse_chunk_drops_a_role_only_chunk() {
    let data = r#"{"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}]}"#;

    assert!(parse_chunk(data, "test").is_none());
}

/// An error reported inside the stream is the shape worth noticing.
///
/// The chunk types ignore unknown fields, so before `error` was captured this
/// payload deserialized into a chunk with an empty `choices` and was
/// indistinguishable from the benign case above.
#[test]
fn parse_chunk_captures_an_in_stream_error() {
    let data = r#"{"error":{"message":"upstream exploded","type":"server_error"}}"#;

    let chunk: StreamChunk = serde_json::from_str(data).expect("chunk parses");

    assert_eq!(
        chunk.error,
        Some(json!({"message":"upstream exploded","type":"server_error"}))
    );
    assert!(parse_chunk(data, "test").is_none());
}

/// Capturing `error` must not disturb the ordinary path.
#[test]
fn an_ordinary_chunk_carries_no_error() {
    let data = r#"{"choices":[{"delta":{"content":"hi"},"index":0}]}"#;

    let chunk: StreamChunk = serde_json::from_str(data).expect("chunk parses");

    assert_eq!(chunk.error, None);
}

/// Parallel tool calls arrive as one assistant message each and belong in a
/// single `tool_calls` array.
#[test]
fn merging_assistant_messages_gathers_every_tool_call() {
    let merged = merge_consecutive_assistant_messages(vec![
        json!({"role": "assistant", "tool_calls": [{"id": "a"}]}),
        json!({"role": "assistant", "tool_calls": [{"id": "b"}]}),
    ]);

    assert_eq!(merged, vec![json!({
        "role": "assistant",
        "tool_calls": [{"id": "a"}, {"id": "b"}],
    })]);
}

/// Two responses of one kind in a turn are two halves of one message: a stream
/// retry commits what it had before resending, and an interrupt-and-continue
/// does the same, so the conversation holds both.
///
/// Folding them has to keep both halves.
/// Text the model already produced is history, and the next request carries it.
#[test]
fn merging_assistant_messages_keeps_both_halves_of_the_text() {
    let merged = merge_consecutive_assistant_messages(vec![
        json!({"role": "user", "content": "question"}),
        json!({"role": "assistant", "reasoning_content": "first thought, "}),
        json!({"role": "assistant", "reasoning_content": "second thought"}),
        json!({"role": "assistant", "content": "first half, "}),
        json!({"role": "assistant", "content": "second half"}),
        json!({"role": "user", "content": "follow-up"}),
    ]);

    assert_eq!(merged, vec![
        json!({"role": "user", "content": "question"}),
        json!({
            "role": "assistant",
            "reasoning_content": "first thought, second thought",
            "content": "first half, second half",
        }),
        json!({"role": "user", "content": "follow-up"}),
    ]);
}
