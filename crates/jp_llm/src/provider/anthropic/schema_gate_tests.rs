use std::fmt::Write as _;

use futures::stream;
use jp_config::{assistant::tool_choice::ToolChoice, providers::llm::LlmProviderConfig};
use jp_conversation::{ConversationStream, event::ChatRequest, thread::Thread};
use jp_test::mock::{MockServer, POST};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Map, Value, json};
use test_log::test;

use super::{
    super::{Anthropic, table_details},
    *,
};
use crate::{
    credential::Credential,
    error::{StreamError, StreamErrorKind},
    provider::Provider as _,
    query::{ChatQuery, Truncation},
};

/// Run `items` through [`withhold_until_accepted`] and map errors to their
/// [`StreamErrorKind`].
async fn gated(items: Vec<Result<Event, StreamError>>) -> Vec<Result<Event, StreamErrorKind>> {
    withhold_until_accepted(Box::pin(stream::iter(items)))
        .map(|item| item.map_err(|error| error.kind))
        .collect()
        .await
}

#[test(tokio::test)]
async fn a_finished_tool_call_is_released_when_the_response_is_accepted() {
    let events = gated(vec![
        Ok(Event::ResponseStart),
        Ok(Event::reasoning(0, "Look it up.")),
        Ok(Event::flush(0)),
        Ok(Event::tool_call_start(1, "call_1", "lookup")),
        Ok(Event::tool_call_args(1, "{}")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::Completed)),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::reasoning(0, "Look it up.")),
        Ok(Event::flush(0)),
        Ok(Event::tool_call_start(1, "call_1", "lookup")),
        Ok(Event::tool_call_args(1, "{}")),
        Ok(Event::KeepAlive),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]);
}

#[test(tokio::test)]
async fn a_rejected_response_never_yields_its_finished_tool_calls() {
    let events = gated(vec![
        Ok(Event::message(0, "Reading both.")),
        Ok(Event::flush(0)),
        Ok(Event::tool_call_start(1, "call_1", "read")),
        Ok(Event::flush(1)),
        Ok(Event::tool_call_start(2, "call_2", "read")),
        Err(StreamError::unusable_response("rejected")),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::message(0, "Reading both.")),
        Ok(Event::flush(0)),
        Ok(Event::tool_call_start(1, "call_1", "read")),
        Ok(Event::KeepAlive),
        Ok(Event::tool_call_start(2, "call_2", "read")),
        Err(StreamErrorKind::UnusableResponse { retryable: true }),
    ]);
}

#[test(tokio::test)]
async fn a_rejected_response_never_yields_its_structured_output() {
    let events = gated(vec![
        Ok(Event::structured(0, "{\"name\": \"Al")),
        Ok(Event::flush(0)),
        Err(StreamError::unusable_response("rejected")),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Err(StreamErrorKind::UnusableResponse { retryable: true }),
    ]);
}

/// Text after a tool call waits with it, so the terminal shows both in the
/// order the conversation records them.
#[test(tokio::test)]
async fn content_after_a_withheld_tool_call_keeps_its_place() {
    let events = gated(vec![
        Ok(Event::tool_call_start(0, "call_1", "read")),
        Ok(Event::flush(0)),
        Ok(Event::message(1, "And then.")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::Completed)),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::tool_call_start(0, "call_1", "read")),
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Ok(Event::flush(0)),
        Ok(Event::message(1, "And then.")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]);
}

/// A call that finished streaming can still hold a truncated argument value
/// when the response runs out of tokens, so it stays incomplete.
/// The text after it is kept.
#[test(tokio::test)]
async fn a_truncated_response_drops_its_tool_calls_but_keeps_its_text() {
    let events = gated(vec![
        Ok(Event::tool_call_start(0, "call_1", "write")),
        Ok(Event::tool_call_args(0, r#"{"content": "half"}"#)),
        Ok(Event::flush(0)),
        Ok(Event::message(1, "And then.")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::MaxTokens)),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::tool_call_start(0, "call_1", "write")),
        Ok(Event::tool_call_args(0, r#"{"content": "half"}"#)),
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Ok(Event::message(1, "And then.")),
        Ok(Event::flush(1)),
        Ok(Event::Finished(FinishReason::MaxTokens)),
    ]);
}

#[test(tokio::test)]
async fn a_refusal_drops_withheld_events() {
    let refused = FinishReason::Refused {
        category: None,
        explanation: None,
    };
    let events = gated(vec![
        Ok(Event::structured(0, "{}")),
        Ok(Event::flush(0)),
        Ok(Event::Finished(refused.clone())),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Ok(Event::Finished(refused)),
    ]);
}

/// The forced-tool retry joins two responses into one stream without a terminal
/// event between them.
#[test(tokio::test)]
async fn a_following_response_releases_the_previous_one() {
    let events = gated(vec![
        Ok(Event::tool_call_start(0, "call_1", "read")),
        Ok(Event::flush(0)),
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "call_2", "write")),
        Ok(Event::flush(0)),
        Err(StreamError::unusable_response("rejected")),
    ])
    .await;

    assert_eq!(events, vec![
        Ok(Event::tool_call_start(0, "call_1", "read")),
        Ok(Event::KeepAlive),
        Ok(Event::flush(0)),
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "call_2", "write")),
        Ok(Event::KeepAlive),
        Err(StreamErrorKind::UnusableResponse { retryable: true }),
    ]);
}

/// SSE response body that streams the `content` events and ends with
/// `stop_reason`.
fn sse_body(content: Vec<Value>, stop_reason: &str) -> String {
    let mut events = vec![json!({
        "type": "message_start",
        "message": {
            "model": "claude-test",
            "id": "msg_test",
            "type": "message",
            "role": "assistant",
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1},
        },
    })];
    events.extend(content);
    events.push(json!({
        "type": "message_delta",
        "delta": {"stop_reason": stop_reason, "stop_sequence": null},
        "usage": {"input_tokens": 1, "output_tokens": 1},
    }));
    events.push(json!({"type": "message_stop"}));

    let mut body = String::new();
    for event in events {
        let name = event["type"].as_str().unwrap();
        write!(body, "event: {name}\ndata: {event}\n\n").unwrap();
    }
    body
}

/// Send `query` to `model` and return the events yielded by the provider when
/// the API answers with `body`.
async fn send(
    model: &str,
    beta_headers: Vec<String>,
    query: ChatQuery,
    body: String,
) -> Vec<Result<Event, StreamErrorKind>> {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(body);
        })
        .await;

    let mut config = LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    config.beta_headers = beta_headers;
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let mut details = table_details(&model.parse().unwrap()).unwrap();
    details.structured_output = Some(true);

    provider
        .chat_completion_stream(&details, query)
        .await
        .unwrap()
        .map(|item| item.map_err(|error| error.kind))
        .collect()
        .await
}

/// Request a call to `lookup`, whose arguments match `parameters`, from `model`
/// and return the events yielded by the provider when the call finishes before
/// the response ends with `stop_reason`.
async fn respond(
    model: &str,
    parameters: Value,
    stop_reason: &str,
) -> Vec<Result<Event, StreamErrorKind>> {
    let body = sse_body(
        vec![
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": {"type": "tool_use", "id": "toolu_1", "name": "lookup", "input": {}},
            }),
            json!({"type": "content_block_stop", "index": 0}),
        ],
        stop_reason,
    );
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("Look it up."),
        },
        tools: vec![ToolDefinition {
            name: "lookup".to_owned(),
            docs: ToolDocs::default(),
            parameters,
        }],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };
    let beta_headers = vec!["structured-outputs-2025-10-27".to_owned()];

    send(model, beta_headers, query, body).await
}

fn closed_schema() -> Value {
    json!({"type": "object", "properties": {}})
}

/// A request with an output schema is gated without any tools or beta headers.
#[test(tokio::test)]
async fn a_late_schema_failure_yields_no_structured_output() {
    let body = sse_body(
        vec![
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": {"type": "text", "text": ""},
            }),
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": {"type": "text_delta", "text": r#"{"name": "Al"#},
            }),
        ],
        "schema_enforcement_failed",
    );
    let request = ChatRequest {
        content: "Extract the name.".into(),
        schema: Some(Map::from_iter([
            ("type".into(), json!("object")),
            ("properties".into(), json!({"name": {"type": "string"}})),
        ])),
        resources: vec![],
        author: None,
    };
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn(request),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let events = send("claude-opus-5-6", vec![], query, body).await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::KeepAlive),
        Ok(Event::KeepAlive),
        Err(StreamErrorKind::UnusableResponse { retryable: true }),
    ]);
}

#[test(tokio::test)]
async fn a_late_schema_failure_yields_no_tool_call_flush() {
    let events = respond(
        "claude-opus-5-6",
        closed_schema(),
        "schema_enforcement_failed",
    )
    .await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "toolu_1", "lookup")),
        Ok(Event::KeepAlive),
        Err(StreamErrorKind::UnusableResponse { retryable: true }),
    ]);
}

#[test(tokio::test)]
async fn a_response_that_fills_the_context_window_yields_no_tool_call_flush() {
    let events = respond(
        "claude-opus-5-6",
        closed_schema(),
        "model_context_window_exceeded",
    )
    .await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "toolu_1", "lookup")),
        Ok(Event::KeepAlive),
        Ok(Event::Finished(FinishReason::Other(
            "model_context_window_exceeded".into()
        ))),
    ]);
}

/// A model missing from the catalog may be newer than Claude 5.5.
#[test(tokio::test)]
async fn an_unlisted_model_is_gated() {
    let events = respond("claude-opus-9", closed_schema(), "tool_use").await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "toolu_1", "lookup")),
        Ok(Event::KeepAlive),
        Ok(Event::flush(0)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]);
}

#[test(tokio::test)]
async fn a_model_that_guarantees_its_schemas_is_not_gated() {
    let events = respond("claude-opus-5-5", closed_schema(), "tool_use").await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "toolu_1", "lookup")),
        Ok(Event::flush(0)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]);
}

/// A tool with a free-form object parameter is sent without `strict`, so the
/// response has no schema to fail.
#[test(tokio::test)]
async fn a_request_without_strict_tools_is_not_gated() {
    let parameters = json!({
        "type": "object",
        "properties": {"body": {"type": "object"}},
    });
    let events = respond("claude-opus-5-6", parameters, "tool_use").await;

    assert_eq!(events, vec![
        Ok(Event::ResponseStart),
        Ok(Event::tool_call_start(0, "toolu_1", "lookup")),
        Ok(Event::flush(0)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]);
}
