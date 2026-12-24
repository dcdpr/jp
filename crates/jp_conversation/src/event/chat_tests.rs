use serde_json::json;

use super::*;
use crate::{ConversationEvent, EventKind};

#[test]
fn chat_request_with_schema_roundtrip() {
    let request = ChatRequest {
        content: "Extract contacts".into(),
        schema: Some(Map::from_iter([("type".into(), json!("object"))])),
        resources: vec![],
        author: None,
    };

    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["content"], "Extract contacts");
    assert_eq!(json["schema"]["type"], "object");

    let deserialized: ChatRequest = serde_json::from_value(json).unwrap();
    assert_eq!(deserialized, request);
}

#[test]
fn chat_request_without_schema_omits_field() {
    let request = ChatRequest::from("hello");
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("schema").is_none());
}

#[test]
fn old_chat_request_json_deserializes_with_schema_none() {
    let json = json!({ "content": "hello" });
    let request: ChatRequest = serde_json::from_value(json).unwrap();
    assert_eq!(request.content, "hello");
    assert!(request.schema.is_none());
}

fn notes() -> Resource {
    Resource::text("file:///notes.md", "The trip starts in Paris.").with_name("notes.md")
}

#[test]
fn a_request_without_resources_stores_its_content_as_a_string() {
    let request = ChatRequest::from("Where does the trip start?");

    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"content":"Where does the trip start?"}"#
    );
}

#[test]
fn a_request_with_resources_stores_its_content_as_blocks() {
    let mut request = ChatRequest::from("Where does the trip start?");
    request.attach("file:///notes.md", notes());

    let stored = serde_json::to_string(&request).unwrap();

    assert_eq!(
        stored,
        r#"{"content":[{"type":"text","text":"Where does the trip start?"},{"type":"resource","resource":{"uri":"file:///notes.md","name":"notes.md","text":"The trip starts in Paris."},"_meta":{"computer.jp/attachments":["file:///notes.md"]}}]}"#
    );
    assert_eq!(
        serde_json::from_str::<ChatRequest>(&stored).unwrap(),
        request
    );
}

/// A request never writes this form, but it is the array layout with no
/// resource in it.
#[test]
fn a_lone_text_block_loads_as_a_request_without_resources() {
    let request: ChatRequest =
        serde_json::from_value(json!({ "content": [{ "type": "text", "text": "hello" }] }))
            .unwrap();

    assert_eq!(request, ChatRequest::from("hello"));
}

fn load_error(content: &Value) -> String {
    serde_json::from_value::<ChatRequest>(json!({ "content": content }))
        .unwrap_err()
        .to_string()
}

#[test]
fn content_that_is_neither_a_string_nor_an_array_fails_to_load() {
    assert_eq!(
        load_error(&json!({ "type": "text", "text": "hello" })),
        "chat request `content` must be a string or an array of content blocks, got an object"
    );
}

#[test]
fn an_empty_content_array_fails_to_load() {
    assert_eq!(
        load_error(&json!([])),
        "chat request `content` array is empty; expected a `text` block first"
    );
}

#[test]
fn a_content_array_that_starts_with_a_resource_fails_to_load() {
    let resource = serde_json::to_value(notes()).unwrap();

    assert_eq!(
        load_error(&json!([resource])),
        "chat request `content[0]` must be a `text` block: unknown variant `resource`, expected \
         `text`"
    );
}

#[test]
fn a_second_text_block_fails_to_load() {
    let blocks = json!([
        { "type": "text", "text": "hello" },
        { "type": "text", "text": "again" },
    ]);

    assert_eq!(
        load_error(&blocks),
        "chat request `content[1]` must be a `resource` block: unknown variant `text`, expected \
         `resource`"
    );
}

/// Reject unknown keys instead of dropping them on round-trip.
#[test]
fn a_text_block_with_an_unknown_key_fails_to_load() {
    let blocks = json!([{ "type": "text", "text": "hello", "annotations": {} }]);

    assert_eq!(
        load_error(&blocks),
        "chat request `content[0]` must be a `text` block: unknown field `annotations`, expected \
         `type` or `text`"
    );
}

#[test]
fn an_attached_resource_lists_its_declaration() {
    let mut request = ChatRequest::from("hello");

    request.attach("file:///notes.md", notes());

    assert_eq!(request.resources, vec![Resource {
        metadata: Some(Map::from_iter([(
            "computer.jp/attachments".to_owned(),
            json!(["file:///notes.md"])
        )])),
        ..notes()
    }]);
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///notes.md"
    ]);
}

/// A pattern and a path can resolve to the same file in one invocation.
/// The file is recorded once, for both declarations.
#[test]
fn two_declarations_of_one_resource_give_one_snapshot_that_lists_both() {
    let mut request = ChatRequest::from("hello");

    request.attach("file:///*.md", notes());
    request.attach("file:///notes.md", notes());

    assert_eq!(request.resources, vec![Resource {
        metadata: Some(Map::from_iter([(
            "computer.jp/attachments".to_owned(),
            json!(["file:///*.md", "file:///notes.md"])
        )])),
        ..notes()
    }]);
}

#[test]
fn a_declaration_is_listed_once_per_resource() {
    let mut request = ChatRequest::from("hello");

    request.attach("file:///notes.md", notes());
    request.attach("file:///notes.md", notes());

    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///notes.md"
    ]);
}

/// A glob resolves to several resources, and each of them lists the glob.
#[test]
fn every_resource_of_a_declaration_lists_it() {
    let mut request = ChatRequest::from("hello");

    request.attach("file:///*.md", notes());
    request.attach("file:///*.md", Resource::text("file:///todo.md", "Pack."));

    assert_eq!(
        request
            .resources
            .iter()
            .map(|r| r.uri.as_str())
            .collect::<Vec<_>>(),
        vec!["file:///notes.md", "file:///todo.md"]
    );
    assert_eq!(request.attached_declarations().collect::<Vec<_>>(), vec![
        "file:///*.md",
        "file:///*.md"
    ]);
}

#[test]
fn structured_response_roundtrip() {
    let event = ConversationEvent::now(ChatResponse::structured(json!({"name": "Alice"})));
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["data"]["name"], "Alice");

    let deserialized: ConversationEvent = serde_json::from_value(json).unwrap();
    let resp = deserialized.as_chat_response().unwrap();
    assert!(resp.is_structured());
    assert_eq!(resp.as_structured_data(), Some(&json!({"name": "Alice"})));
}

#[test]
fn untagged_deserialization_distinguishes_variants() {
    let msg_json = json!({ "message": "hello" });
    let msg: ChatResponse = serde_json::from_value(msg_json).unwrap();
    assert!(msg.is_message());

    let reason_json = json!({ "reasoning": "let me think" });
    let reason: ChatResponse = serde_json::from_value(reason_json).unwrap();
    assert!(reason.is_reasoning());

    let structured_json = json!({ "data": { "key": "value" } });
    let structured: ChatResponse = serde_json::from_value(structured_json).unwrap();
    assert!(structured.is_structured());
}

#[test]
fn every_variant_serializes_with_a_listed_content_key() {
    let responses = [
        ChatResponse::message("hello"),
        ChatResponse::reasoning("let me think"),
        ChatResponse::structured(json!({"key": "value"})),
    ];

    for response in responses {
        // Exhaustive, so a new variant stops compiling here until it has a
        // sample above and a key in `CONTENT_KEYS`.
        let key = match &response {
            ChatResponse::Message { .. } => "message",
            ChatResponse::Reasoning { .. } => "reasoning",
            ChatResponse::Structured { .. } => "data",
        };

        let json = serde_json::to_value(&response).unwrap();
        assert!(
            json.get(key).is_some(),
            "{response:?} is not stored under {key:?}"
        );
        assert!(
            ChatResponse::CONTENT_KEYS.contains(&key),
            "{key:?} is missing from CONTENT_KEYS"
        );
    }
}

#[test]
fn structured_within_event_kind_roundtrip() {
    let kind = EventKind::ChatResponse(ChatResponse::structured(json!([1, 2, 3])));
    let json = serde_json::to_value(&kind).unwrap();
    assert_eq!(json["type"], "chat_response");
    assert_eq!(json["data"], json!([1, 2, 3]));

    let deserialized: EventKind = serde_json::from_value(json).unwrap();
    match deserialized {
        EventKind::ChatResponse(ChatResponse::Structured { data }) => {
            assert_eq!(data, json!([1, 2, 3]));
        }
        other => panic!("expected Structured, got {other:?}"),
    }
}
