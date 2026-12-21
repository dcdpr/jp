use jp_tool::{Outcome, Question, content::Role};
use serde_json::json;

use super::*;

#[test]
fn native_content_round_trips_through_shared_result() {
    let wire = json!({
        "content": [
            {"type":"text", "text":"first", "_meta":{"vendor":"text"}, "annotations":{"audience":["assistant"],"priority":0.5}},
            {"type":"image", "data":"aW1hZ2U=", "mimeType":"image/png", "_meta":{"vendor":"image"}},
            {"type":"audio", "data":"YXVkaW8=", "mimeType":"audio/wav"},
            {"type":"resource", "resource":{"uri":"file:///a", "text":"embedded", "mimeType":"text/plain", "_meta":{"inner":true}}, "_meta":{"outer":true}},
            {"type":"resource", "resource":{"uri":"file:///b", "blob":"YmxvYg=="}},
            {"type":"resource_link", "uri":"file:///c", "name":"c", "size":42, "icons":[{"src":"file:///icon", "theme":"dark"}]}
        ],
        "structuredContent":{"number":42},
        "_meta":{"vendor":{"preserved":true}},
        "isError":false
    });
    let native = serde_json::from_value(wire.clone()).unwrap();
    let result = from_mcp(native).unwrap();
    assert_eq!(result.content.len(), 6);
    assert!(matches!(result.content[1], ContentBlock::Image(_)));
    // Image, audio, and links contribute no text, and a blob resource
    // contributes its URI rather than its bytes.
    assert_eq!(result.to_text(), "first\n\nembedded\n\nfile:///b");
    assert!(!result.is_error());
    assert_eq!(serde_json::to_value(to_mcp(result).unwrap()).unwrap(), wire);
}

/// The JSON of one resource block as `to_mcp` writes it.
fn mcp_block(resource: Resource) -> Value {
    let result = ToolResult {
        content: vec![ContentBlock::Resource(resource)],
        status: ToolStatus::Success,
        structured_content: None,
        metadata: None,
    };

    serde_json::to_value(to_mcp(result).unwrap()).unwrap()["content"][0].take()
}

/// `Resource` and rmcp each define the JSON of a `resource` block.
/// A conversation stores the first form, and an MCP client receives the second,
/// so the two must not drift apart.
#[test]
fn a_text_resource_serializes_as_the_block_sent_over_mcp() {
    let resource = Resource {
        mime_type: Some("text/plain".to_owned()),
        annotations: Some(Annotations {
            audience: Some(vec![Role::Assistant]),
            priority: Some(0.5),
            last_modified: Some("2026-12-18T09:00:00Z".to_owned()),
        }),
        metadata: Some(Map::from_iter([("outer".to_owned(), json!(true))])),
        content_metadata: Some(Map::from_iter([("inner".to_owned(), json!(true))])),
        ..Resource::text("file:///a", "embedded")
    };

    assert_eq!(
        serde_json::to_value(&resource).unwrap(),
        mcp_block(resource)
    );
}

#[test]
fn a_binary_resource_serializes_as_the_block_sent_over_mcp() {
    let resource = Resource::blob("file:///b", b"blob".to_vec(), "application/octet-stream");

    assert_eq!(
        serde_json::to_value(&resource).unwrap(),
        mcp_block(resource)
    );
}

#[test]
fn error_details_survive_mcp_encoding() {
    let result = ToolResult::from(Outcome::Error {
        message: "busy".into(),
        trace: vec!["upstream".into()],
        transient: true,
    });
    let native = to_mcp(result.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&native).unwrap(),
        json!({
            "content":[{"type":"text","text":"busy\n\nTrace:\nupstream"}],
            "isError":true,
            "_meta":{"computer.jp/error":{"transient":true,"trace":["upstream"]}}
        })
    );
    let decoded = from_mcp(native).unwrap();
    assert_eq!(decoded.status, result.status);
    assert!(decoded.is_error());
    assert_eq!(decoded.to_text(), "busy\n\nTrace:\nupstream");
}

#[test]
fn unresolved_input_cannot_be_sent_as_final_output() {
    let result = ToolResult::from(Outcome::NeedsInput {
        question: Question::boolean("confirm", "Proceed?").unwrap(),
    });
    assert!(matches!(
        to_mcp(result),
        Err(ResultError::UnansweredQuestion)
    ));
}

#[test]
fn error_metadata_extensions_and_empty_audience_survive() {
    let wire = json!({
        "content":[{"type":"text","text":"failed", "annotations":{"audience":[]}}],
        "isError":true,
        "_meta":{"computer.jp/error":{"transient":false,"trace":[],"vendorCode":17}}
    });
    let result = from_mcp(serde_json::from_value(wire.clone()).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(to_mcp(result).unwrap()).unwrap(), wire);
}

#[test]
fn malformed_error_metadata_is_rejected() {
    let wire = json!({"content":[], "isError":true, "_meta":{"computer.jp/error":{"transient":"yes", "trace":[]}}});
    let error = from_mcp(serde_json::from_value(wire).unwrap()).unwrap_err();
    assert!(error.is_data());
}

#[test]
fn omitted_status_is_preserved() {
    let wire = json!({"content":[]});
    let result = from_mcp(serde_json::from_value(wire.clone()).unwrap()).unwrap();
    assert_eq!(result.status, ToolStatus::Unspecified);
    assert_eq!(serde_json::to_value(to_mcp(result).unwrap()).unwrap(), wire);
}
