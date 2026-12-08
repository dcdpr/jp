use async_anthropic::types::{self, ExtendedThinking, ThinkingDisplay};
use futures::StreamExt as _;
use jp_config::{
    PartialAppConfig,
    assistant::tool_choice::ToolChoice,
    model::parameters::{PartialReasoningConfig, ServiceTier},
    providers::llm::LlmProviderConfig,
};
use jp_conversation::{ConversationStream, thread::Thread};
use jp_test::mock::{MockServer, POST};
use test_log::test;

use super::{
    super::{Anthropic, BetaFeatures, FAST_MODE_BETA, PROVIDER, create_request, table_details},
    *,
};
use crate::{
    credential::Credential,
    event::{Event, FinishReason},
    provider::Provider as _,
    query::{ChatQuery, Truncation},
};

const DROP_BLOCK: Option<ThinkingBlockBinding> = Some(ThinkingBlockBinding {
    prefix_mismatch_behavior: PrefixMismatchBehavior::DropBlock,
});

/// A one-turn query whose conversation config has `delta` applied.
fn query(delta: PartialAppConfig) -> ChatQuery {
    let mut events = ConversationStream::new_test().with_turn("test");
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

fn reasoning_off() -> PartialAppConfig {
    let mut delta = PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    delta
}

fn fast_mode() -> PartialAppConfig {
    let mut delta = PartialAppConfig::empty();
    delta.assistant.model.parameters.service_tier = Some(ServiceTier::Priority);
    delta
}

/// The request built for `model`, with no beta headers configured.
fn request_for(model: &ModelDetails, delta: PartialAppConfig) -> CreateMessagesRequest {
    create_request(model, query(delta), true, &BetaFeatures::default(), false)
        .unwrap()
        .0
}

/// The request built for the override table's `model`, with no beta headers
/// configured.
fn request(model: &str, delta: PartialAppConfig) -> CreateMessagesRequest {
    request_for(&table_details(&model.parse().unwrap()).unwrap(), delta)
}

#[test]
fn a_model_with_preserved_thinking_asks_the_api_to_drop_mismatched_blocks() {
    let request = request("claude-fable-5-2", PartialAppConfig::empty());

    assert_eq!(
        request.thinking,
        Some(ExtendedThinking::Adaptive {
            display: Some(ThinkingDisplay::Summarized),
            block_binding: DROP_BLOCK,
        })
    );
    assert_eq!(request.betas, [THINKING_BINDING_BETA]);
}

#[test]
fn a_model_without_preserved_thinking_gets_no_block_binding() {
    let request = request("claude-opus-5", PartialAppConfig::empty());

    assert_eq!(
        request.thinking,
        Some(ExtendedThinking::Adaptive {
            display: Some(ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );
    assert_eq!(request.betas, Vec::<String>::new());
}

// `between_tools` and `disabled` take no other field: `block_binding` beside
// either is a 400 on every model.
#[test]
fn between_tools_thinking_carries_no_block_binding() {
    let request = request("claude-sonnet-5-5", reasoning_off());

    assert_eq!(
        serde_json::to_value(request.thinking).unwrap(),
        serde_json::json!({ "type": "between_tools" })
    );
    assert_eq!(request.betas, Vec::<String>::new());
}

#[test]
fn disabled_thinking_carries_no_block_binding() {
    let request = request("claude-haiku-5-5", reasoning_off());

    assert_eq!(
        serde_json::to_value(request.thinking).unwrap(),
        serde_json::json!({ "type": "disabled" })
    );
    assert_eq!(request.betas, Vec::<String>::new());
}

/// A live lookup can report no thinking capability for a model the override
/// table flags, which sends the request down the inferred-adaptive path.
#[test]
fn inferred_adaptive_thinking_carries_the_block_binding() {
    let mut model = ModelDetails::empty((PROVIDER, "claude-fable-5-2").try_into().unwrap());
    model.features.push(PRESERVED_THINKING);

    let request = request_for(&model, PartialAppConfig::empty());

    assert_eq!(
        request.thinking,
        Some(ExtendedThinking::Adaptive {
            display: Some(ThinkingDisplay::Summarized),
            block_binding: DROP_BLOCK,
        })
    );
    assert_eq!(request.betas, [THINKING_BINDING_BETA]);
}

#[test]
fn a_fast_mode_request_asks_for_both_betas() {
    let request = request("claude-fable-5-2", fast_mode());

    assert_eq!(request.betas, [FAST_MODE_BETA, THINKING_BINDING_BETA]);
}

#[test]
fn a_request_that_already_asks_for_the_beta_does_not_repeat_it() {
    let mut request = request("claude-fable-5-2", PartialAppConfig::empty());

    require_beta(&mut request);

    assert_eq!(request.betas, [THINKING_BINDING_BETA]);
}

#[test]
fn the_override_table_flags_the_models_with_preserved_thinking() {
    let flagged = |name: &str| {
        table_details(&name.parse().unwrap())
            .unwrap()
            .features
            .contains(&PRESERVED_THINKING)
    };

    assert!(flagged("claude-fable-5-2"));
    assert!(flagged("claude-fable-5-1"));
    assert!(flagged("claude-opus-5-5"));
    assert!(flagged("claude-sonnet-5-5"));
    assert!(flagged("claude-haiku-5-5"));

    assert!(!flagged("claude-fable-5"));
    assert!(!flagged("claude-opus-5"));
    assert!(!flagged("claude-sonnet-5"));
    assert!(!flagged("claude-opus-4-8"));
}

#[test]
fn the_prefix_mismatch_behavior_of_a_block_binding_can_be_replaced() {
    let mut request = types::CreateMessagesRequestBuilder::default()
        .model("claude-fable-5-2".to_owned())
        .messages(vec![])
        .thinking(ExtendedThinking::Adaptive {
            display: None,
            block_binding: DROP_BLOCK,
        })
        .build()
        .unwrap();

    set_prefix_mismatch_behavior(&mut request, PrefixMismatchBehavior::Error);

    assert_eq!(
        request.thinking,
        Some(ExtendedThinking::Adaptive {
            display: None,
            block_binding: Some(ThinkingBlockBinding {
                prefix_mismatch_behavior: PrefixMismatchBehavior::Error,
            }),
        })
    );
}

#[test]
fn replacing_the_behavior_adds_no_block_binding() {
    let mut request = types::CreateMessagesRequestBuilder::default()
        .model("claude-opus-5".to_owned())
        .messages(vec![])
        .thinking(ExtendedThinking::Adaptive {
            display: None,
            block_binding: None,
        })
        .build()
        .unwrap();

    set_prefix_mismatch_behavior(&mut request, PrefixMismatchBehavior::Error);

    assert_eq!(
        request.thinking,
        Some(ExtendedThinking::Adaptive {
            display: None,
            block_binding: None,
        })
    );
}

/// A streamed response that completes with one text block.
fn completed_sse_body() -> String {
    [
        r"event: message_start",
        r#"data: {"type":"message_start","message":{"model":"claude-fable-5-2","id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1},"input_transformations":[{"type":"thinking_dropped","path":"messages.1.content.0","reason":"prefix_binding_mismatch"},{"type":"not_known_yet"}]}}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"done"}}"#,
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

/// A provider for the mock `server`, with no beta headers configured.
fn provider_at(server: &MockServer) -> Anthropic {
    let mut config = LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();

    Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()))
}

/// Send a one-turn query to Claude Fable 5.2 and return the response's events.
async fn send(provider: &Anthropic, delta: PartialAppConfig) -> Vec<Event> {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();

    provider
        .chat_completion_stream(&model, query(delta))
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<_, _>>()
        .expect("the mock server answers the request it expects")
}

/// The production provider sends `drop_block` and adds the beta header itself,
/// and a response that lists transformations, known or not, completes normally.
#[test(tokio::test)]
async fn the_provider_sends_drop_block_with_the_beta_header() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .header("anthropic-beta", "thinking-binding-controls-2026-08-01")
                .body_includes(r#""block_binding":{"prefix_mismatch_behavior":"drop_block"}"#);
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(completed_sse_body());
        })
        .await;

    let events = send(&provider_at(&server), PartialAppConfig::empty()).await;

    assert_eq!(endpoint.calls_async().await, 1);
    assert_eq!(
        events.last(),
        Some(&Event::Finished(FinishReason::Completed))
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, Event::Notice(_))),
        "a dropped block is logged, not printed: {events:?}"
    );
}

#[test(tokio::test)]
async fn a_provider_built_for_recorded_tests_sends_error() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .body_includes(r#""block_binding":{"prefix_mismatch_behavior":"error"}"#);
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(completed_sse_body());
        })
        .await;
    let provider = provider_at(&server).with_prefix_mismatch(PrefixMismatchBehavior::Error);

    send(&provider, PartialAppConfig::empty()).await;

    assert_eq!(endpoint.calls_async().await, 1);
}

/// A user's own beta headers and the ones JP adds travel in one header.
#[test(tokio::test)]
async fn a_fast_mode_request_carries_every_beta_in_one_header() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/messages")
                .header(
                    "anthropic-beta",
                    "interleaved-thinking-2025-05-14,fast-mode-2026-02-01,\
                     thinking-binding-controls-2026-08-01",
                )
                .body_includes(r#""block_binding":{"prefix_mismatch_behavior":"drop_block"}"#)
                .body_includes(r#""speed":"fast""#);
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(completed_sse_body());
        })
        .await;
    let mut config = LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    config.beta_headers = vec!["interleaved-thinking-2025-05-14".to_owned()];
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));

    send(&provider, fast_mode()).await;

    assert_eq!(endpoint.calls_async().await, 1);
}
