use serde_json::json;

use super::*;

#[test_log::test(tokio::test)]
async fn test_deserialize_response() {
    let response = json!({
      "id": "msg_01KkaCASJuaAgTWD2wqdbwC8",
      "type": "message",
      "role": "assistant",
      "model": "claude-3-5-sonnet-20241022",
      "content": [
        {
          "type": "text",
          "text": "Hi! How can I help you today?"
        }
      ],
      "stop_reason": "end_turn",
      "stop_sequence": null,
      "usage": {
        "input_tokens": 10,
        "cache_creation_input_tokens": 0,
        "cache_read_input_tokens": 0,
        "output_tokens": 12
      }
    })
    .to_string();

    let response = serde_json::from_str::<CreateMessagesResponse>(&response).unwrap();

    let usage = response.usage.as_ref().unwrap();

    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(12));
    assert_eq!(
        response.id,
        Some("msg_01KkaCASJuaAgTWD2wqdbwC8".to_string())
    );
    assert_eq!(
        response.model,
        Some("claude-3-5-sonnet-20241022".to_string())
    );
    assert_eq!(response.stop_reason, Some("end_turn".to_string()));
    assert_eq!(response.stop_sequence, None);
    assert_eq!(
        response
            .messages()
            .first()
            .unwrap()
            .content
            .first()
            .unwrap()
            .as_text(),
        Some(&Text {
            text: "Hi! How can I help you today?".to_string(),
            cache_control: None,
        })
    );
}

#[test_log::test(tokio::test)]
async fn test_from_str() {
    let message: Message = "Hello world!".into();

    assert_eq!(message, Message {
        role: MessageRole::User,
        content: MessageContentList(vec![MessageContent::Text(Text {
            text: "Hello world!".to_string(),
            cache_control: None,
        })]),
    });

    assert_eq!(message.text(), Some("Hello world!".to_string()));
}

#[test]
fn adaptive_thinking_serializes_a_block_binding_only_when_set() {
    let bound = ExtendedThinking::Adaptive {
        display: Some(ThinkingDisplay::Summarized),
        block_binding: Some(ThinkingBlockBinding {
            prefix_mismatch_behavior: PrefixMismatchBehavior::DropBlock,
        }),
    };

    assert_eq!(
        serde_json::to_value(bound).unwrap(),
        json!({
            "type": "adaptive",
            "display": "summarized",
            "block_binding": { "prefix_mismatch_behavior": "drop_block" }
        })
    );

    // Sending `block_binding` without the beta header is a 400, so an unset
    // one must leave no key behind.
    let unbound = ExtendedThinking::Adaptive {
        display: None,
        block_binding: None,
    };

    assert_eq!(
        serde_json::to_value(unbound).unwrap(),
        json!({ "type": "adaptive" })
    );
}

#[test]
fn prefix_mismatch_error_serializes_as_error() {
    let binding = ThinkingBlockBinding {
        prefix_mismatch_behavior: PrefixMismatchBehavior::Error,
    };

    assert_eq!(
        serde_json::to_value(binding).unwrap(),
        json!({ "prefix_mismatch_behavior": "error" })
    );
}

#[test]
fn message_start_carries_input_transformations() {
    let event = json!({
        "type": "message_start",
        "message": {
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "claude-opus-5-5",
            "content": [],
            "input_transformations": [{
                "type": "thinking_dropped",
                "path": "messages.1.content.0",
                "reason": "prefix_binding_mismatch"
            }]
        }
    });

    let MessagesStreamEvent::MessageStart { message, .. } = serde_json::from_value(event).unwrap()
    else {
        panic!("expected a message_start event");
    };

    assert_eq!(
        message.input_transformations,
        Some(vec![InputTransformation {
            kind: "thinking_dropped".to_owned(),
            reason: Some("prefix_binding_mismatch".to_owned()),
            path: Some("messages.1.content.0".to_owned()),
        }])
    );
}

#[test]
fn message_start_without_the_beta_has_no_input_transformations() {
    let event = json!({
        "type": "message_start",
        "message": {
            "id": "msg_1",
            "role": "assistant",
            "model": "claude-opus-5-5",
            "content": []
        }
    });

    let MessagesStreamEvent::MessageStart { message, .. } = serde_json::from_value(event).unwrap()
    else {
        panic!("expected a message_start event");
    };

    assert_eq!(message.input_transformations, None);
}

#[test]
fn message_delta_carries_input_transformations() {
    let event = json!({
        "type": "message_delta",
        "delta": { "stop_reason": "end_turn" },
        "input_transformations": [{
            "type": "thinking_dropped",
            "path": "messages.3.content.0",
            "reason": "model_binding_mismatch"
        }]
    });

    let MessagesStreamEvent::MessageDelta {
        input_transformations,
        ..
    } = serde_json::from_value(event).unwrap()
    else {
        panic!("expected a message_delta event");
    };

    assert_eq!(
        input_transformations,
        Some(vec![InputTransformation {
            kind: "thinking_dropped".to_owned(),
            reason: Some("model_binding_mismatch".to_owned()),
            path: Some("messages.3.content.0".to_owned()),
        }])
    );
}

// Anthropic adds entry types over time and asks clients to ignore the ones
// they do not know, so an entry of an unknown shape must still deserialize.
#[test]
fn an_unknown_input_transformation_deserializes() {
    let entry = json!({ "type": "something_new", "detail": { "count": 2 } });

    assert_eq!(
        serde_json::from_value::<InputTransformation>(entry).unwrap(),
        InputTransformation {
            kind: "something_new".to_owned(),
            reason: None,
            path: None,
        }
    );
}
