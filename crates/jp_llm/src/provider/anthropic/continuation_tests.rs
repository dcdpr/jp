use assert_matches::assert_matches;
use async_anthropic::types::Thinking;
use futures::{StreamExt as _, stream};
use jp_config::{assistant::tool_choice::ToolChoice, providers::llm::LlmProviderConfig};
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse, EventKind, ToolCallRequest, ToolCallResponse},
    thread::Thread,
};
use jp_test::mock::{MockServer, POST};
use serde_json::{Map, json};
use test_log::test;

use super::{
    super::{Anthropic, BetaFeatures, PROVIDER, create_request, table_details},
    *,
};
use crate::{
    credential::Credential,
    error::StreamError,
    event::{EventMatcher, EventPart, FinishReason, PatchAction, record_patches},
    event_builder::EventBuilder,
    provider::Provider as _,
    query::{ChatQuery, Truncation},
};

fn message(role: MessageRole, content: Vec<MessageContent>) -> Message {
    Message {
        role,
        content: MessageContentList(content),
    }
}

fn text(text: &str) -> MessageContent {
    MessageContent::Text(text.into())
}

fn thinking(signature: &str) -> MessageContent {
    MessageContent::Thinking(Thinking {
        thinking: "Thinking about the question.".to_owned(),
        signature: Some(signature.to_owned()),
    })
}

fn redacted_thinking(data: &str) -> MessageContent {
    MessageContent::RedactedThinking {
        data: data.to_owned(),
    }
}

/// A patch that removes `key` from the event whose metadata holds `value` under
/// it.
fn unsign_patch(key: &str, value: &str) -> EventPatch {
    EventPatch {
        matcher: EventMatcher::MetadataValue {
            key: key.to_owned(),
            value: value.to_owned(),
        },
        action: PatchAction::RemoveMetadata(key.to_owned()),
    }
}

fn model_with_prefill(prefill: bool) -> ModelDetails {
    ModelDetails {
        prefill: Some(prefill),
        ..ModelDetails::empty((PROVIDER, "claude-test").try_into().unwrap())
    }
}

#[test]
fn a_conversation_ending_with_a_user_message_is_not_continued() {
    let mut messages = vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![
            thinking("sig_1"),
            text("Answer"),
        ]),
        message(MessageRole::User, vec![text("Thanks.")]),
    ];

    let continuation = continue_trailing_assistant(&mut messages, &model_with_prefill(false));

    assert_eq!(continuation, None);
    assert_eq!(messages, vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![
            thinking("sig_1"),
            text("Answer"),
        ]),
        message(MessageRole::User, vec![text("Thanks.")]),
    ]);
}

#[test]
fn a_trailing_assistant_message_with_text_is_resumed_without_its_thinking() {
    let mut messages = vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![
            thinking("sig_1"),
            text("The answer starts"),
        ]),
    ];

    let continuation = continue_trailing_assistant(&mut messages, &model_with_prefill(false));

    assert_eq!(continuation, Some(Continuation::Resume));
    assert_eq!(messages, vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![text("The answer starts")]),
        message(MessageRole::User, vec![text(CONTINUE_MESSAGE)]),
    ]);
}

/// A model that supports prefill continues the trailing assistant message
/// itself, so the request carries no continue message.
#[test]
fn a_model_with_prefill_continues_the_trailing_assistant_message_itself() {
    let mut messages = vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![
            redacted_thinking("payload_1"),
            text("The answer starts"),
        ]),
    ];

    let continuation = continue_trailing_assistant(&mut messages, &model_with_prefill(true));

    assert_eq!(continuation, None);
    assert_eq!(messages, vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![text("The answer starts")]),
    ]);
}

#[test]
fn a_trailing_assistant_message_of_only_thinking_is_removed_and_restarted() {
    let mut messages = vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![
            thinking("sig_1"),
            redacted_thinking("payload_1"),
        ]),
    ];

    let continuation = continue_trailing_assistant(&mut messages, &model_with_prefill(false));

    assert_eq!(
        continuation,
        Some(Continuation::Restart {
            superseded: vec![
                unsign_patch(THINKING_SIGNATURE_KEY, "sig_1"),
                unsign_patch(REDACTED_THINKING_KEY, "payload_1"),
            ],
        })
    );
    assert_eq!(messages, vec![message(MessageRole::User, vec![text(
        "Question"
    )])]);
}

/// An assistant message that is removed leaves nothing to prefill, so the
/// response restarts on a model with prefill support as well.
#[test]
fn a_model_with_prefill_restarts_a_trailing_assistant_message_of_only_thinking() {
    let mut messages = vec![
        message(MessageRole::User, vec![text("Question")]),
        message(MessageRole::Assistant, vec![thinking("sig_1")]),
    ];

    let continuation = continue_trailing_assistant(&mut messages, &model_with_prefill(true));

    assert_eq!(
        continuation,
        Some(Continuation::Restart {
            superseded: vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")],
        })
    );
    assert_eq!(messages, vec![message(MessageRole::User, vec![text(
        "Question"
    )])]);
}

/// Collect the items `continuation` yields for a response of `events`.
async fn applied(
    continuation: Continuation,
    events: Vec<Result<Event, StreamError>>,
) -> Vec<Result<Event, StreamError>> {
    continuation
        .apply(Box::pin(stream::iter(events)))
        .collect()
        .await
}

#[test(tokio::test)]
async fn a_restart_yields_its_patches_before_the_first_part() {
    let restart = Continuation::Restart {
        superseded: vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")],
    };

    let events = applied(restart, vec![
        Ok(Event::KeepAlive),
        Ok(Event::reasoning(0, "Second attempt.")),
        Ok(Event::flush(0)),
        Ok(Event::message(1, "Answer")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::Completed)),
    ])
    .await;

    let events: Vec<_> = events.into_iter().map(Result::unwrap).collect();
    assert_eq!(events, vec![
        Event::KeepAlive,
        Event::Patch(vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")]),
        Event::reasoning(0, "Second attempt."),
        Event::flush(0),
        Event::message(1, "Answer"),
        Event::flush(1),
        Event::Finished(FinishReason::Completed),
    ]);
}

/// The removed thinking is the only stored content of a response whose restart
/// produced nothing, so it keeps its signature.
#[test(tokio::test)]
async fn a_restart_that_fails_before_any_part_yields_no_patch() {
    let restart = Continuation::Restart {
        superseded: vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")],
    };

    let events = applied(restart, vec![
        Ok(Event::KeepAlive),
        Err(StreamError::transient("connection reset")),
    ])
    .await;

    assert_matches!(events.as_slice(), [Ok(Event::KeepAlive), Err(_)]);
}

#[test(tokio::test)]
async fn a_restart_that_completes_without_a_part_yields_no_patch() {
    let restart = Continuation::Restart {
        superseded: vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")],
    };

    let events = applied(restart, vec![Ok(Event::Finished(FinishReason::Completed))]).await;

    assert_matches!(events.as_slice(), [Ok(Event::Finished(
        FinishReason::Completed
    ))]);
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

/// SSE response body containing signed thinking, a `redacted_thinking` block,
/// and text.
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

/// Send `events` to Claude Fable 5.2 at `server` and record the response in
/// `events`: each flushed event is appended, and each patch is recorded as an
/// overlay.
///
/// Returns the appended events.
async fn respond(server: &MockServer, events: &mut ConversationStream) -> Vec<ConversationEvent> {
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
        match event.expect("mock server should return a valid SSE stream") {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                let flushed = builder.handle_flush(index, metadata).unwrap();
                events.extend(flushed.clone());
                stored.extend(flushed);
            }
            Event::Patch(patches) => {
                record_patches(events, &patches);
            }
            _ => {}
        }
    }

    stored
}

/// The completed thinking from the interrupted response keeps its signature and
/// is replayed on the next request.
/// The continuation's thinking was generated after the unpersisted continue
/// message, so it is stored without a signature and omitted from later
/// requests.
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

    let continuation = respond(&server, &mut events).await;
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

/// SSE response body containing signed thinking and a tool call.
fn restarted_sse_body() -> String {
    [
        r"event: message_start",
        r#"data: {"type":"message_start","message":{"model":"claude-fable-5-2","id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Second attempt."}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_2"}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"city\":\"Paris\"}"}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":1}"#,
        "",
        r"event: message_delta",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"input_tokens":1,"output_tokens":1}}"#,
        "",
        r"event: message_stop",
        r#"data: {"type":"message_stop"}"#,
        "",
        "",
    ]
    .join("\n")
}

/// A stream that fails after a completed thinking block leaves that block as
/// the only assistant content, so the next request repeats the failed one and
/// the response starts over.
/// The restarted response was produced without the failed attempt's thinking
/// before it, so later requests replay the restarted response alone.
#[test(tokio::test)]
async fn the_next_request_replays_the_restarted_thinking_but_not_the_failed_attempt() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .body_excludes("sig_1");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(restarted_sse_body());
        })
        .await;

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("First attempt."))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_1"),
    ]);

    let restarted = respond(&server, &mut events).await;
    assert_eq!(endpoint.calls_async().await, 1);

    let stored: Vec<_> = restarted
        .into_iter()
        .map(|event| (event.kind, event.metadata))
        .collect();
    assert_eq!(stored, vec![
        (
            EventKind::ChatResponse(ChatResponse::reasoning("Second attempt.")),
            Map::from_iter([(THINKING_SIGNATURE_KEY.to_owned(), json!("sig_2"))]),
        ),
        (
            EventKind::ToolCallRequest(ToolCallRequest {
                id: "toolu_1".to_owned(),
                name: "get_weather".to_owned(),
                arguments: Map::from_iter([("city".to_owned(), json!("Paris"))]),
            }),
            Map::new(),
        ),
    ]);

    events.extend([ConversationEvent::now(ToolCallResponse {
        id: "toolu_1".to_owned(),
        result: Ok("Sunny".to_owned()),
    })]);
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let (next, ..) = create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert_eq!(
        serde_json::to_value(&next.messages).unwrap(),
        json!([
            {"role": "user", "content": [{"type": "text", "text": "Question"}]},
            {"role": "assistant", "content": [
                {
                    "type": "thinking",
                    "thinking": "Second attempt.",
                    "signature": "sig_2",
                },
                {
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "get_weather",
                    "input": {"city": "Paris"},
                },
            ]},
            {"role": "user", "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_1",
                "content": "Sunny",
                "is_error": false,
            }]},
        ])
    );
}

#[test]
fn a_request_for_a_new_turn_reports_no_continuation() {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let events = ConversationStream::new_test().with_turn("Question");

    let (.., continuation) =
        create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert_eq!(continuation, None);
}

#[test]
fn a_request_for_a_trailing_assistant_message_reports_a_resume() {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([ConversationEvent::now(ChatResponse::message(
        "The answer starts",
    ))]);

    let (.., continuation) =
        create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert_eq!(continuation, Some(Continuation::Resume));
}

#[test]
fn a_request_for_trailing_thinking_reports_a_restart_that_supersedes_it() {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("First attempt."))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_1"),
    ]);

    let (.., continuation) =
        create_request(&model, query(&events), true, &BetaFeatures(vec![])).unwrap();

    assert_eq!(
        continuation,
        Some(Continuation::Restart {
            superseded: vec![unsign_patch(THINKING_SIGNATURE_KEY, "sig_1")],
        })
    );
}
