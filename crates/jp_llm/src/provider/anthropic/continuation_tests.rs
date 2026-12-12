use async_anthropic::types::{CreateMessagesRequestBuilder, Message, MessageContentList};
use futures::StreamExt as _;
use jp_config::{assistant::tool_choice::ToolChoice, providers::llm::LlmProviderConfig};
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse},
    thread::Thread,
};
use jp_test::mock::{MockServer, POST};
use serde_json::{Map, json};
use test_log::test;

use super::{
    super::{Anthropic, BetaFeatures, create_request, table_details},
    *,
};
use crate::{
    credential::Credential,
    event::EventPart,
    event_builder::EventBuilder,
    provider::Provider as _,
    query::{ChatQuery, Truncation},
};

fn request(messages: Vec<Message>) -> CreateMessagesRequest {
    CreateMessagesRequestBuilder::default()
        .model("claude-fable-5-2".to_owned())
        .messages(messages)
        .build()
        .unwrap()
}

fn message(role: MessageRole, text: &str) -> Message {
    Message {
        role,
        content: MessageContentList(vec![MessageContent::Text(text.into())]),
    }
}

#[test]
fn a_request_ending_with_the_continue_message_is_a_continuation() {
    let request = request(vec![
        message(MessageRole::User, "Question"),
        message(MessageRole::Assistant, "The answer starts"),
        message(MessageRole::User, CONTINUE_MESSAGE),
    ]);

    assert!(is_continuation(&request));
}

#[test]
fn a_request_ending_with_a_user_prompt_is_not_a_continuation() {
    let request = request(vec![message(MessageRole::User, "Question")]);

    assert!(!is_continuation(&request));
}

/// A model that supports prefill continues the trailing assistant message
/// itself, so the request carries no continue message.
#[test]
fn a_request_ending_with_an_assistant_prefill_is_not_a_continuation() {
    let request = request(vec![
        message(MessageRole::User, "Question"),
        message(MessageRole::Assistant, "The answer starts"),
    ]);

    assert!(!is_continuation(&request));
}

#[test]
fn unsign_keeps_metadata_other_than_the_signature_and_redacted_payload() {
    let event = Event::Part {
        index: 0,
        part: EventPart::Reasoning(String::new()),
        metadata: Map::from_iter([
            (THINKING_SIGNATURE_KEY.to_owned(), json!("sig")),
            (REDACTED_THINKING_KEY.to_owned(), json!("payload")),
            ("other".to_owned(), json!(1)),
        ]),
    };

    assert_eq!(unsign(event), Event::Part {
        index: 0,
        part: EventPart::Reasoning(String::new()),
        metadata: Map::from_iter([("other".to_owned(), json!(1))]),
    });
}

/// The response to the continue request: thinking with a signature, a
/// `redacted_thinking` block, and the rest of the answer.
fn continuation_sse_body() -> String {
    [
        r"event: message_start",
        r#"data: {"type":"message_start","message":{"model":"claude-fable-5-2","id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"I was asked to continue."}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_2"}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"encrypted"}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":1}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":" and ends here."}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":2}"#,
        "",
        r"event: message_delta",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"input_tokens":1,"output_tokens":1}}"#,
        "",
        r"event: message_stop",
        r#"data: {"type":"message_stop"}"#,
        "",
        "",
    ]
    .join("\n")
}

fn query(events: &ConversationStream) -> ChatQuery {
    ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events: events.clone(),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    }
}

/// Send `events` to Claude Fable 5.2 at `server`, and return the conversation
/// events the response stores.
async fn respond(server: &MockServer, events: &ConversationStream) -> Vec<ConversationEvent> {
    let mut config = LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();

    let mut stream = provider
        .chat_completion_stream(&model, query(events))
        .await
        .unwrap();

    let mut builder = EventBuilder::new();
    let mut stored = vec![];
    while let Some(event) = stream.next().await {
        match event.expect("the mock server answers the request it expects") {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                stored.extend(builder.handle_flush(index, metadata).unwrap());
            }
            _ => {}
        }
    }

    stored
}

/// The thinking the interrupted response completed keeps its signature, so the
/// next request replays it after the content it was produced after.
/// The continuation's thinking was produced after the continue message, which
/// is not stored, so it is stored without a signature and left out.
#[test(tokio::test)]
async fn the_next_request_replays_the_interrupted_thinking_but_not_the_continuation() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .body_includes(CONTINUE_MESSAGE);
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(continuation_sse_body());
        })
        .await;

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("Thinking about the question."))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_1"),
        ConversationEvent::now(ChatResponse::message("The answer starts")),
    ]);

    let continuation = respond(&server, &events).await;
    assert_eq!(endpoint.calls_async().await, 1);

    let stored: Vec<_> = continuation
        .iter()
        .map(|event| (event.as_chat_response().cloned(), event.metadata.clone()))
        .collect();
    assert_eq!(stored, vec![
        (
            Some(ChatResponse::reasoning("I was asked to continue.")),
            Map::new()
        ),
        (Some(ChatResponse::reasoning("")), Map::new()),
        (Some(ChatResponse::message(" and ends here.")), Map::new()),
    ]);

    events.extend(continuation);
    events.start_turn(ChatRequest::from("Thanks."));
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let (next, ..) = create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert_eq!(
        serde_json::to_value(&next.messages).unwrap(),
        json!([
            {"role": "user", "content": [{"type": "text", "text": "Question"}]},
            {"role": "assistant", "content": [
                {
                    "type": "thinking",
                    "thinking": "Thinking about the question.",
                    "signature": "sig_1",
                },
                {"type": "text", "text": "The answer starts"},
                {"type": "text", "text": " and ends here."},
            ]},
            {"role": "user", "content": [{"type": "text", "text": "Thanks."}]},
        ])
    );
}

#[test]
fn a_request_for_a_new_turn_is_not_a_continuation() {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let events = ConversationStream::new_test().with_turn("Question");

    let (request, ..) =
        create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert!(!is_continuation(&request));
}

#[test]
fn a_request_for_a_trailing_assistant_message_is_a_continuation() {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([ConversationEvent::now(ChatResponse::message(
        "The answer starts",
    ))]);

    let (request, ..) =
        create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert!(is_continuation(&request));
}
