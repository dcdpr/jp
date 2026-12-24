//! The stored forms of a chat request, loaded and written back byte for byte.
//!
//! Each fixture is the content of an `events.json` file.

use jp_config::PartialAppConfig;
use jp_content::Resource;
use serde_json::Value;

use crate::{event::ChatRequest, stream::ConversationStream};

/// Requests stored in the plain string form (without attached resources).
const STRING_FORM: &str = r#"[
  {
    "event_id": "turn001",
    "timestamp": "2026-12-01 09:00:00.0",
    "type": "turn_start"
  },
  {
    "event_id": "chat001",
    "timestamp": "2026-12-01 09:00:00.0",
    "type": "chat_request",
    "content": "Review this file."
  },
  {
    "event_id": "reply01",
    "timestamp": "2026-12-01 09:00:05.0",
    "type": "chat_response",
    "message": "It looks fine."
  },
  {
    "event_id": "turn002",
    "timestamp": "2026-12-01 09:01:00.5",
    "type": "turn_start"
  },
  {
    "event_id": "chat002",
    "timestamp": "2026-12-01 09:01:00.5",
    "type": "chat_request",
    "content": "Extract the contacts.",
    "schema": {
      "type": "object"
    },
    "author": "Jean",
    "metadata": {
      "cache_breakpoint": true
    }
  }
]"#;

/// A request in the array form, holding a text resource and a binary one.
///
/// The text of `src/main.rs` is `fn main() {}`, base64-encoded at rest.
const ARRAY_FORM: &str = r#"[
  {
    "event_id": "turn001",
    "timestamp": "2026-12-01 09:00:00.0",
    "type": "turn_start"
  },
  {
    "event_id": "chat001",
    "timestamp": "2026-12-01 09:00:00.0",
    "type": "chat_request",
    "content": [
      {
        "type": "text",
        "text": "Review these files."
      },
      {
        "type": "resource",
        "resource": {
          "uri": "file:///src/main.rs",
          "name": "src/main.rs",
          "text": "Zm4gbWFpbigpIHt9"
        },
        "_meta": {
          "computer.jp/attachments": [
            "file:///src/main.rs"
          ]
        }
      },
      {
        "type": "resource",
        "resource": {
          "uri": "file:///logo.png",
          "name": "logo.png",
          "mimeType": "image/png",
          "blob": "iVBORw0KGgo="
        },
        "_meta": {
          "computer.jp/attachments": [
            "file:///*.png",
            "file:///logo.png"
          ]
        }
      }
    ],
    "author": "Jean"
  }
]"#;

fn load(events: &str) -> ConversationStream {
    let (base_config, _) = ConversationStream::new_test().to_parts().unwrap();
    let events: Vec<Value> = serde_json::from_str(events).unwrap();

    ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap()
}

fn write(stream: &ConversationStream) -> String {
    let (_, events) = stream.to_parts().unwrap();

    serde_json::to_string_pretty(&events).unwrap()
}

fn requests(stream: &ConversationStream) -> Vec<&ChatRequest> {
    stream
        .iter()
        .filter_map(|event| event.as_chat_request())
        .collect()
}

#[test]
fn requests_in_the_string_form_are_written_back_byte_for_byte() {
    let stream = load(STRING_FORM);

    assert_eq!(write(&stream), STRING_FORM);
}

#[test]
fn a_request_in_the_string_form_loads_without_resources() {
    let stream = load(STRING_FORM);

    assert_eq!(requests(&stream), vec![
        &ChatRequest::from("Review this file."),
        &ChatRequest {
            content: "Extract the contacts.".to_owned(),
            schema: serde_json::from_str(r#"{"type":"object"}"#).unwrap(),
            resources: vec![],
            author: Some("Jean".to_owned()),
        },
    ]);
}

#[test]
fn a_request_with_a_text_and_a_binary_resource_is_written_back_byte_for_byte() {
    let stream = load(ARRAY_FORM);

    assert_eq!(write(&stream), ARRAY_FORM);
}

/// The base64 at rest is decoded on load: a resource in memory holds its text
/// as text and its binary content as bytes.
#[test]
fn a_request_in_the_array_form_loads_its_resources() {
    let stream = load(ARRAY_FORM);

    let mut request = ChatRequest {
        content: "Review these files.".to_owned(),
        schema: None,
        resources: vec![],
        author: Some("Jean".to_owned()),
    };
    request.attach(
        "file:///src/main.rs",
        Resource::text("file:///src/main.rs", "fn main() {}").with_name("src/main.rs"),
    );
    let logo = Resource::blob(
        "file:///logo.png",
        vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
        "image/png",
    )
    .with_name("logo.png");
    request.attach("file:///*.png", logo.clone());
    request.attach("file:///logo.png", logo);

    assert_eq!(requests(&stream), vec![&request]);
}
