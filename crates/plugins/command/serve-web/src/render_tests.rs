use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

#[test]
fn render_empty_events() {
    let events = render_events(&[]);
    assert!(events.is_empty());
}

#[test]
fn render_chat_request_and_response() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "Hello"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:02Z", "message": "Hi there"}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2); // no separator for first turn

    assert!(matches!(&rendered[0], RenderedEvent::UserMessage { html } if html.contains("Hello")));
    assert!(
        matches!(&rendered[1], RenderedEvent::AssistantMessage { html } if html.contains("Hi there"))
    );
}

/// A request with attached resources stores its message as the `text` block
/// that opens `content`.
#[test]
fn a_request_with_attached_resources_renders_its_message() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({
            "type": "chat_request",
            "timestamp": "2025-01-01T00:00:01Z",
            "content": [
                {"type": "text", "text": "Review this file."},
                {
                    "type": "resource",
                    "resource": {"uri": "file:///src/main.rs", "text": "fn main() {}"}
                }
            ]
        }),
    ];

    let rendered = render_events(&events);

    let [RenderedEvent::UserMessage { html }] = rendered.as_slice() else {
        panic!("expected one user message, got {} events", rendered.len());
    };
    assert_eq!(html, &markdown_to_html("Review this file."));
}

#[test]
fn render_turn_separator() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "First"}),
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:01:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:01:01Z", "content": "Second"}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 3);
    assert!(matches!(&rendered[0], RenderedEvent::UserMessage { .. }));
    assert!(matches!(&rendered[1], RenderedEvent::TurnSeparator));
    assert!(matches!(&rendered[2], RenderedEvent::UserMessage { .. }));
}

#[test]
fn render_reasoning() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "think"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:02Z", "reasoning": "Let me think..."}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:03Z", "message": "Done."}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 3);
    assert!(
        matches!(&rendered[1], RenderedEvent::Reasoning { html } if html.contains("Let me think"))
    );
}

/// Consecutive reasoning events form one region, so text broken mid-word across
/// a content-less event in between joins into a single word.
///
/// This is Anthropic's redaction shape as it lands on disk: a thinking block,
/// an opaque `redacted_thinking` block stored with no text, and the thinking
/// continuing after it.
#[test]
fn render_reasoning_events_split_by_a_redacted_event_as_one_region() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "think"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:02Z", "reasoning": "I can test this directly by ver"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:03Z", "reasoning": ""}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:04Z", "reasoning": "ifying the return value."}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2);
    assert!(
        matches!(
            &rendered[1],
            RenderedEvent::Reasoning { html }
                if html.contains("I can test this directly by verifying the return value.")
        ),
        "reasoning events must form one region, got: {:?}",
        rendered[1]
    );
}

/// A blank line stored inside the reasoning text splits the region into two
/// paragraphs, whether it arrived as its own event or inside one.
#[test]
fn render_reasoning_separator_as_a_paragraph_break() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "think"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:02Z", "reasoning": "First section."}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:03Z", "reasoning": "\n\nSecond section."}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2);
    let RenderedEvent::Reasoning { html } = &rendered[1] else {
        panic!("expected one reasoning region, got: {:?}", rendered[1]);
    };
    assert_eq!(
        html.matches("<p>").count(),
        2,
        "a stored separator must open a second paragraph, got: {html:?}"
    );
}

#[test]
fn render_structured_response() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "data"}),
        json!({"type": "chat_response", "timestamp": "2025-01-01T00:00:02Z", "data": {"key": "value"}}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2);
    assert!(matches!(&rendered[1], RenderedEvent::Structured { json } if json.contains("key")));
}

#[test]
fn render_tool_call_with_response() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "go"}),
        json!({
            "type": "tool_call_request",
            "timestamp": "2025-01-01T00:00:02Z",
            "id": "tc_1",
            "name": "read_file",
            "arguments": {"path": "test.rs"}
        }),
        json!({
            "type": "tool_call_response",
            "timestamp": "2025-01-01T00:00:03Z",
            "id": "tc_1",
            "content": "file contents here",
            "is_error": false
        }),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2); // chat_request + tool_call

    match &rendered[1] {
        RenderedEvent::ToolCall {
            name,
            arguments,
            result,
        } => {
            assert_eq!(name, "read_file");
            assert!(arguments.contains("test.rs"));
            assert_eq!(result.as_deref(), Some("file contents here"));
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

#[test]
fn render_tool_call_without_response() {
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "go"}),
        json!({
            "type": "tool_call_request",
            "timestamp": "2025-01-01T00:00:02Z",
            "id": "tc_orphan",
            "name": "some_tool",
            "arguments": {}
        }),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 2);

    match &rendered[1] {
        RenderedEvent::ToolCall { result, .. } => {
            assert!(result.is_none());
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

#[test]
fn config_delta_events_are_skipped() {
    let events = vec![
        json!({"type": "config_delta", "timestamp": "2025-01-01T00:00:00Z", "delta": {}}),
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "hi"}),
    ];

    let rendered = render_events(&events);
    assert_eq!(rendered.len(), 1);
    assert!(matches!(&rendered[0], RenderedEvent::UserMessage { .. }));
}

#[test]
fn plain_text_tool_response() {
    // The host decodes base64 before sending events to the plugin,
    // so content arrives as plain text.
    let events = vec![
        json!({"type": "turn_start", "timestamp": "2025-01-01T00:00:00Z"}),
        json!({"type": "chat_request", "timestamp": "2025-01-01T00:00:01Z", "content": "go"}),
        json!({
            "type": "tool_call_request",
            "timestamp": "2025-01-01T00:00:02Z",
            "id": "tc_1",
            "name": "test",
            "arguments": {"key": "value"}
        }),
        json!({
            "type": "tool_call_response",
            "timestamp": "2025-01-01T00:00:03Z",
            "id": "tc_1",
            "content": "plain text result",
            "is_error": false
        }),
    ];

    let rendered = render_events(&events);
    match &rendered[1] {
        RenderedEvent::ToolCall {
            result, arguments, ..
        } => {
            assert_eq!(result.as_deref(), Some("plain text result"));
            assert!(arguments.contains("value"));
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

#[test]
fn markdown_html_is_escaped() {
    // Untrusted conversation content must not inject live HTML.
    let html = markdown_to_html("<script>alert(1)</script>\n\nhi");
    assert!(!html.contains("<script"), "raw HTML leaked: {html}");
    // Surrounding markdown still renders.
    assert!(html.contains("hi"));
}

#[test]
fn markdown_table_is_wrapped_in_a_scroll_container() {
    let html = markdown_to_html("| a | b |\n| - | - |\n| 1 | 2 |");

    let expected = "<div class=\"table-scroll\"><table>\n<thead>\n<tr>\n<th>a</th>\n<th>b</th>\n</\
                    tr>\n</thead>\n<tbody>\n<tr>\n<td>1</td>\n<td>2</td>\n</tr>\n</tbody>\n</\
                    table></div>\n";
    assert_eq!(html, expected);
}

#[test]
fn markdown_aligned_table_is_wrapped() {
    // Alignment lands on the cells, so the opening tag stays a bare `<table>` and
    // the string replacement still finds it.
    let html = markdown_to_html("| a | b |\n| :- | -: |\n| 1 | 2 |");

    let expected =
        "<div class=\"table-scroll\"><table>\n<thead>\n<tr>\n<th align=\"left\">a</th>\n<th \
         align=\"right\">b</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td align=\"left\">1</td>\n<td \
         align=\"right\">2</td>\n</tr>\n</tbody>\n</table></div>\n";
    assert_eq!(html, expected);
}

#[test]
fn markdown_without_a_table_is_not_wrapped() {
    assert_eq!(markdown_to_html("hi"), "<p>hi</p>\n");
}

#[test]
fn truncate_multibyte_is_boundary_safe() {
    // 4 bytes each; 3 chars = 12 bytes, over the 10-byte budget.
    let s = "😀😀😀";
    let out = truncate(s, 10);
    assert!(out.ends_with("... (truncated)"));
    // Cut on a char boundary: 10 rounds down to 8 bytes = 2 emoji.
    assert!(out.starts_with("😀😀\n"));
}

#[test]
fn truncate_short_string_is_unchanged() {
    assert_eq!(truncate("hello", 10), "hello");
}

// RenderedEvent doesn't derive Debug, add a basic impl for panic messages.
impl std::fmt::Debug for RenderedEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TurnSeparator => write!(f, "TurnSeparator"),
            Self::UserMessage { .. } => write!(f, "UserMessage"),
            Self::AssistantMessage { .. } => write!(f, "AssistantMessage"),
            Self::Reasoning { .. } => write!(f, "Reasoning"),
            Self::Structured { .. } => write!(f, "Structured"),
            Self::ToolCall { name, .. } => write!(f, "ToolCall({name})"),
        }
    }
}
