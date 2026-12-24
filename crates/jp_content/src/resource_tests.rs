use serde_json::json;

use super::*;
use crate::Role;

#[test]
fn a_text_resource_is_written_as_a_resource_block() {
    let resource = Resource::text("file:///src/main.rs", "fn main() {}").with_name("src/main.rs");

    assert_eq!(
        serde_json::to_string(&resource).unwrap(),
        r#"{"type":"resource","resource":{"uri":"file:///src/main.rs","name":"src/main.rs","text":"fn main() {}"}}"#
    );
}

#[test]
fn every_optional_key_is_written_when_set() {
    let resource = Resource {
        uri: "file:///notes.md".to_owned(),
        content: ResourceContent::Text("# Notes".to_owned()),
        mime_type: Some("text/markdown".to_owned()),
        annotations: Some(Annotations {
            audience: Some(vec![Role::Assistant]),
            priority: Some(0.5),
            last_modified: Some("2026-12-18T09:00:00Z".to_owned()),
        }),
        name: Some("notes.md".to_owned()),
        title: Some("Notes".to_owned()),
        description: Some("Meeting notes.".to_owned()),
        formatted: Some("```md\n# Notes\n```".to_owned()),
        metadata: Some(Map::from_iter([("outer".to_owned(), json!(true))])),
        content_metadata: Some(Map::from_iter([("inner".to_owned(), json!(1))])),
    };

    let written = serde_json::to_string(&resource).unwrap();

    assert_eq!(
        written,
        r##"{"type":"resource","resource":{"uri":"file:///notes.md","name":"notes.md","title":"Notes","description":"Meeting notes.","mimeType":"text/markdown","text":"# Notes","formatted":"```md\n# Notes\n```","_meta":{"inner":1}},"annotations":{"audience":["assistant"],"priority":0.5,"lastModified":"2026-12-18T09:00:00Z"},"_meta":{"outer":true}}"##
    );
    assert_eq!(
        serde_json::from_str::<Resource>(&written).unwrap(),
        resource
    );
}

#[test]
fn a_binary_resource_is_written_as_a_base64_blob() {
    let resource = Resource::blob(
        "file:///logo.png",
        vec![0x89, 0x50, 0x4e, 0x47],
        "image/png",
    );

    let written = serde_json::to_string(&resource).unwrap();

    assert_eq!(
        written,
        r#"{"type":"resource","resource":{"uri":"file:///logo.png","mimeType":"image/png","blob":"iVBORw=="}}"#
    );
    assert_eq!(
        serde_json::from_str::<Resource>(&written).unwrap(),
        resource
    );
}

/// Base64 received from an MCP server serializes unchanged and deserializes to
/// decoded bytes.
#[test]
fn an_encoded_blob_is_written_as_received_and_read_as_bytes() {
    let resource = Resource {
        content: ResourceContent::EncodedBlob("YmxvYg==".to_owned()),
        ..Resource::text("file:///b", "")
    };

    let written = serde_json::to_string(&resource).unwrap();

    assert_eq!(
        written,
        r#"{"type":"resource","resource":{"uri":"file:///b","blob":"YmxvYg=="}}"#
    );
    assert_eq!(
        serde_json::from_str::<Resource>(&written).unwrap().content,
        ResourceContent::Blob(b"blob".to_vec())
    );
}

#[test]
fn a_blob_that_is_not_base64_is_rejected() {
    let error = serde_json::from_value::<Resource>(json!({
        "type": "resource",
        "resource": { "uri": "file:///b", "blob": "not base64!" },
    }))
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "resource `blob` is not base64: Invalid symbol 32, offset 3."
    );
}

#[test]
fn a_resource_with_text_and_blob_is_rejected() {
    let error = serde_json::from_value::<Resource>(json!({
        "type": "resource",
        "resource": { "uri": "file:///b", "text": "blob", "blob": "YmxvYg==" },
    }))
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "resource holds both `text` and `blob`; expected one of them"
    );
}

#[test]
fn a_resource_without_content_is_rejected() {
    let error = serde_json::from_value::<Resource>(json!({
        "type": "resource",
        "resource": { "uri": "file:///b" },
    }))
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "resource holds neither `text` nor `blob`"
    );
}

/// Reject unknown keys instead of silently dropping them on round-trip.
#[test]
fn an_unknown_key_is_rejected() {
    let on_the_block = serde_json::from_value::<Resource>(json!({
        "type": "resource",
        "resource": { "uri": "file:///b", "text": "b" },
        "formatted": "b",
    }))
    .unwrap_err();
    assert_eq!(
        on_the_block.to_string(),
        "unknown field `formatted`, expected one of `type`, `resource`, `annotations`, `_meta`"
    );

    let on_the_resource = serde_json::from_value::<Resource>(json!({
        "type": "resource",
        "resource": { "uri": "file:///b", "text": "b", "size": 1 },
    }))
    .unwrap_err();
    assert_eq!(
        on_the_resource.to_string(),
        "unknown field `size`, expected one of `uri`, `name`, `title`, `description`, `mimeType`, \
         `text`, `blob`, `formatted`, `_meta`"
    );
}

#[test]
fn a_block_of_another_type_is_rejected() {
    let error = serde_json::from_value::<Resource>(json!({
        "type": "text",
        "resource": { "uri": "file:///b", "text": "b" },
    }))
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "unknown variant `text`, expected `resource`"
    );
}

#[test]
fn a_resource_without_a_name_is_shown_by_its_uri() {
    let unnamed = Resource::text("cmd://date", "Fri Dec 18 2026");
    let named = unnamed.clone().with_name("date");

    assert_eq!(unnamed.display_name(), "cmd://date");
    assert_eq!(named.display_name(), "date");
}
