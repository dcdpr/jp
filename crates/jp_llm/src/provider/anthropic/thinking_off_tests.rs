use futures::StreamExt as _;
use jp_config::{
    PartialAppConfig, assistant::tool_choice::ToolChoice,
    model::parameters::PartialReasoningConfig, providers::llm::LlmProviderConfig,
};
use jp_conversation::{
    ConversationStream,
    event::{ChatResponse, ConversationEvent, ToolCallRequest, ToolCallResponse},
    thread::Thread,
};
use jp_test::mock::{MockServer, POST};
use serde_json::{Map, Value, json};
use test_log::test;

use super::{
    super::{Anthropic, BetaFeatures, THINKING_SIGNATURE_KEY, create_request, table_details},
    *,
};
use crate::{
    credential::Credential,
    event::{Event, FinishReason},
    provider::Provider as _,
    query::{ChatQuery, Truncation},
};

fn reasoning_off() -> PartialAppConfig {
    let mut delta = PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    delta
}

fn query(mut events: ConversationStream, delta: PartialAppConfig) -> ChatQuery {
    events.add_config_delta(delta);

    ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    }
}

/// The messages built for the override table's `model`, as JSON, before and
/// after earlier thinking is omitted.
fn messages(model: &str, events: ConversationStream, delta: PartialAppConfig) -> (Value, Value) {
    let model = table_details(&model.parse().unwrap()).unwrap();
    let mut request = create_request(&model, query(events, delta), true, &BetaFeatures::default())
        .unwrap()
        .0;
    let built = serde_json::to_value(&request.messages).unwrap();

    omit_earlier_thinking(&mut request, &model);

    (built, serde_json::to_value(&request.messages).unwrap())
}

fn signed_reasoning(reasoning: &str, signature: &str) -> ConversationEvent {
    ConversationEvent::now(ChatResponse::reasoning(reasoning))
        .with_metadata_field(THINKING_SIGNATURE_KEY, signature)
}

/// A finished first turn with thinking, followed by a second turn whose
/// thinking led to a tool call that has its result.
fn tool_call_in_second_turn() -> ConversationStream {
    let mut events = ConversationStream::new_test().with_turn("What is 2 + 2?");
    events.extend([
        signed_reasoning("Two plus two.", "sig_1"),
        ConversationEvent::now(ChatResponse::message("4")),
    ]);
    events.start_turn("What is the weather in Paris?");
    events.extend([
        signed_reasoning("I need the weather tool.", "sig_2"),
        ConversationEvent::now(ToolCallRequest {
            id: "call_1".to_owned(),
            name: "get_weather".to_owned(),
            arguments: Map::from_iter([("city".to_owned(), json!("Paris"))]),
        }),
        ConversationEvent::now(ToolCallResponse {
            id: "call_1".to_owned(),
            result: Ok("Sunny.".to_owned()),
        }),
    ]);
    events
}

#[test]
fn a_new_turn_with_thinking_disabled_sends_no_earlier_thinking() {
    let mut events = ConversationStream::new_test().with_turn("What is 2 + 2?");
    events.extend([
        signed_reasoning("Two plus two.", "sig_1"),
        ConversationEvent::now(ChatResponse::message("4")),
    ]);
    events.start_turn("And 3 + 3?");

    let (_, sent) = messages("claude-haiku-5-5", events, reasoning_off());

    assert_eq!(
        sent,
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "What is 2 + 2?" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "4" }] },
            { "role": "user", "content": [{ "type": "text", "text": "And 3 + 3?" }] },
        ])
    );
}

#[test]
fn the_turn_in_progress_keeps_its_thinking_with_between_tools() {
    let (_, sent) = messages(
        "claude-sonnet-5-5",
        tool_call_in_second_turn(),
        reasoning_off(),
    );

    assert_eq!(
        sent,
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "What is 2 + 2?" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "4" }] },
            {
                "role": "user",
                "content": [{ "type": "text", "text": "What is the weather in Paris?" }],
            },
            {
                "role": "assistant",
                "content": [
                    {
                        "type": "thinking",
                        "thinking": "I need the weather tool.",
                        "signature": "sig_2",
                    },
                    {
                        "type": "tool_use",
                        "id": "call_1",
                        "name": "get_weather",
                        "input": { "city": "Paris" },
                    },
                ],
            },
            {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": "Sunny.",
                    "is_error": false,
                }],
            },
        ])
    );
}

#[test]
fn adaptive_thinking_keeps_the_thinking_of_earlier_turns() {
    let (built, sent) = messages(
        "claude-fable-5-2",
        tool_call_in_second_turn(),
        PartialAppConfig::empty(),
    );

    assert_eq!(sent, built);
    assert_eq!(sent[1]["content"][0]["signature"], "sig_1");
}

/// The API ignores the thinking of earlier turns on a model without preserved
/// thinking, so the request is sent as built.
#[test]
fn a_model_without_preserved_thinking_keeps_the_thinking_of_earlier_turns() {
    let (built, sent) = messages(
        "claude-haiku-4-5",
        tool_call_in_second_turn(),
        reasoning_off(),
    );

    assert_eq!(sent, built);
    assert_eq!(sent[1]["content"][0]["signature"], "sig_1");
}

/// An answer that holds only reasoning leaves an assistant message with no
/// content once its thinking is omitted.
#[test]
fn an_emptied_assistant_message_is_removed_and_its_neighbours_joined() {
    let mut events = ConversationStream::new_test().with_turn("What is 2 + 2?");
    events.extend([signed_reasoning("Two plus two.", "sig_1")]);
    events.start_turn("Are you there?");

    let (_, sent) = messages("claude-haiku-5-5", events, reasoning_off());

    assert_eq!(
        sent,
        json!([{
            "role": "user",
            "content": [
                { "type": "text", "text": "What is 2 + 2?" },
                { "type": "text", "text": "Are you there?" },
            ],
        }])
    );
}

/// The beta headers of the request built for the override table's `model`,
/// after earlier thinking is omitted.
fn betas(model: &str, events: ConversationStream, delta: PartialAppConfig) -> Vec<String> {
    let model = table_details(&model.parse().unwrap()).unwrap();
    let mut request = create_request(&model, query(events, delta), true, &BetaFeatures::default())
        .unwrap()
        .0;

    omit_earlier_thinking(&mut request, &model);

    request.betas
}

/// The header asks the API to report a block that fails the prefix check, so it
/// is sent even when no earlier thinking was there to omit.
#[test]
fn thinking_off_asks_for_input_transformations_without_a_block_binding() {
    let events = ConversationStream::new_test().with_turn("What is 2 + 2?");

    assert_eq!(betas("claude-sonnet-5-5", events, reasoning_off()), [
        THINKING_BINDING_BETA
    ]);
}

#[test]
fn a_model_without_preserved_thinking_gets_no_beta_header() {
    assert_eq!(
        betas(
            "claude-haiku-4-5",
            tool_call_in_second_turn(),
            reasoning_off()
        ),
        Vec::<String>::new()
    );
}

fn completed_sse_body() -> String {
    [
        r"event: message_start",
        r#"data: {"type":"message_start","message":{"model":"claude-haiku-5-5","id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Sunny."}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":0}"#,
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

/// The production provider omits the earlier turn's thinking, sends the
/// thinking behind the pending tool call, and asks for `input_transformations`.
#[test(tokio::test)]
async fn the_provider_sends_only_the_current_turns_thinking_with_thinking_off() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .header("anthropic-beta", THINKING_BINDING_BETA)
                .body_includes(r#""thinking":{"type":"disabled"}"#)
                .body_includes(r#""signature":"sig_2""#)
                .body_excludes("sig_1");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(completed_sse_body());
        })
        .await;
    let mut config = LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let model = table_details(&"claude-haiku-5-5".parse().unwrap()).unwrap();

    let events: Vec<Event> = provider
        .chat_completion_stream(&model, query(tool_call_in_second_turn(), reasoning_off()))
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<_, _>>()
        .expect("the mock server answers the request it expects");

    assert_eq!(endpoint.calls_async().await, 1);
    assert_eq!(
        events.last(),
        Some(&Event::Finished(FinishReason::Completed))
    );
}
