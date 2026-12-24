use std::{collections::BTreeMap, time::Duration};

use assert_matches::assert_matches;
use async_anthropic::errors::UnifiedRateLimit;
use indexmap::IndexMap;
use jp_config::{
    model::{
        id::ModelIdConfig,
        parameters::{PartialCustomReasoningConfig, PartialReasoningConfig, ReasoningEffort},
    },
    types::api_key_env::ApiKeyEnv,
};
use jp_conversation::{event::ChatRequest, thread::Thread};
use jp_test::{
    Result, function_name,
    mock::{GET, MockServer, POST},
};
use saphyr::{LoadableYamlNode as _, Yaml};
use serde_json::Map;
use test_log::test;

use super::*;
use crate::{
    provider::CONTINUE_MESSAGE,
    query::Truncation,
    tests::test_support::{TestRequest, run_test},
};

#[path = "fallback_tests.rs"]
mod fallback_tests;

#[path = "request_extension_tests.rs"]
mod request_extension_tests;

#[path = "test_support.rs"]
pub(crate) mod test_support;

// Anthropic's documented trigger for `redacted_thinking` blocks. The literal
// is split so the full string never appears in this file. Otherwise, any
// Anthropic-backed assistant that reads the file gets redacted thinking for
// the rest of its turn.
const MAGIC_STRING: &str = concat!(
    "ANTHROPIC_MAGIC_STRING_",
    "TRIGGER_REDACTED_THINKING_",
    "46C9A13E193C177646C7398A98432ECCCE4C1253D5E2D82641AC0E52CC2876CB",
);

#[test(tokio::test)]
async fn test_redacted_thinking() -> Result {
    let requests = vec![
        TestRequest::chat(PROVIDER)
            .enable_reasoning()
            .chat_request(MAGIC_STRING),
        TestRequest::chat(PROVIDER)
            .chat_request("Do you have access to your redacted thinking content?"),
    ];

    run_test(PROVIDER, function_name!(), requests).await
}

fn provider_at(server: &MockServer) -> Anthropic {
    let mut config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()))
}

fn provider() -> Anthropic {
    let config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()))
}

fn model_served_by_subscription(subscription: bool) -> ModelDetails {
    ModelDetails {
        subscription: Some(subscription),
        ..ModelDetails::empty((PROVIDER, "claude-sonnet-5").try_into().unwrap())
    }
}

// Claude Code replaces a result longer than `anthropic/maxResultSizeChars` with
// a file the model cannot read, so the ceiling an ACP request reports must match
// the value advertised to Claude Code.
#[test]
fn the_acp_route_caps_tool_responses_at_the_size_it_advertises() {
    let provider = provider();
    let model = model_served_by_subscription(true);

    let metadata = Provider::mcp_tool_metadata(&provider, &model);
    let stream = acp_query_stream(Box::pin(stream::empty()));

    assert_eq!(
        metadata,
        Map::from_iter([("anthropic/maxResultSizeChars".into(), 500_000.into())])
    );
    let advertised = metadata["anthropic/maxResultSizeChars"].as_u64().unwrap();
    assert_eq!(
        stream.tool_response_ceiling,
        Some(ByteSize::from_bytes(advertised))
    );
}

#[test]
fn the_api_route_advertises_no_result_size() {
    let provider = provider();
    let model = model_served_by_subscription(false);

    assert_eq!(Provider::mcp_tool_metadata(&provider, &model), Map::new());
}

#[test(tokio::test)]
async fn a_failed_model_lookup_falls_back_to_the_table() {
    let server = MockServer::start_async().await;
    let provider = provider_at(&server);

    let details = provider
        .model_details(&"claude-opus-4-5".parse().unwrap())
        .await
        .expect("a failed lookup does not fail the request");

    assert_eq!(details.id.name.as_ref(), "claude-opus-4-5");
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2025, 8, 1)
    );
    assert_eq!(details.prefill, Some(true));
    assert_eq!(details.context_window, Some(200_000));
    assert_eq!(details.max_output_tokens, Some(64_000));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::budgetted(1_024, None))
    );
    assert_eq!(details.features, vec![
        "interleaved-thinking",
        SAMPLING_PARAMETERS
    ]);
}

#[test]
fn the_table_fallback_matches_the_recorded_listing() {
    let path = jp_test::fixtures_dir().join("anthropic/test_models.yml");
    let fixture = Yaml::load_from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let body = fixture[0]
        .as_mapping_get("then")
        .and_then(|then| then.as_mapping_get("json_body_str"))
        .and_then(Yaml::as_str)
        .expect("the recorded listing body");
    let listing: ListModelsResponse = serde_json::from_str(body).unwrap();

    for model in listing.data {
        let mut reported = map_model(model).unwrap();
        // `table_details` omits `context-editing` because request construction
        // does not read that feature flag.
        reported
            .features
            .retain(|feature| *feature != "context-editing");
        let table = table_details(&reported.id.name).unwrap();

        assert_eq!(
            (
                table.context_window,
                table.max_output_tokens,
                &table.reasoning,
                table.structured_output,
                &table.features,
            ),
            (
                reported.context_window,
                reported.max_output_tokens,
                &reported.reasoning,
                reported.structured_output,
                &reported.features,
            ),
            "{}",
            reported.id
        );
    }
}

#[test]
fn every_active_model_in_the_table_records_what_the_listing_reported() {
    let missing: Vec<_> = MODEL_OVERRIDES
        .values()
        .filter(|overrides| overrides.deprecated == ModelDeprecation::Active)
        .filter(|overrides| overrides.reported.is_none())
        .map(|overrides| overrides.id)
        .collect();

    assert!(
        missing.is_empty(),
        "re-record tests/fixtures/anthropic/test_models.yml and add `reported` for: {missing:?}"
    );
}

#[test]
fn an_unknown_output_limit_falls_back_to_the_default() {
    let config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let model = ModelDetails::empty(
        (PROVIDER, "hf:deepseek-ai/DeepSeek-V4.1-Flash-1017")
            .try_into()
            .unwrap(),
    );
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let body = provider.request_value(&model, query).unwrap();

    assert_eq!(body["max_tokens"], 32_000);
}

#[test(tokio::test)]
async fn a_failed_lookup_of_a_model_the_table_does_not_know_gives_empty_details() {
    let server = MockServer::start_async().await;
    let provider = provider_at(&server);
    let name: Name = "hf:deepseek-ai/DeepSeek-V4.1-Flash-1017".parse().unwrap();

    let details = provider.model_details(&name).await.unwrap();

    assert_eq!(
        details,
        ModelDetails::empty((PROVIDER, name.as_ref()).try_into().unwrap())
    );
}

#[test(tokio::test)]
async fn a_failed_lookup_with_reasoning_unset_requests_summarized_thinking() {
    let server = MockServer::start_async().await;
    let provider = provider_at(&server);

    let details = provider
        .model_details(&"claude-opus-9-9".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(details.reasoning, None);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };
    let body = provider.request_value(&details, query).unwrap();

    assert_eq!(
        body["thinking"],
        serde_json::json!({ "type": "adaptive", "display": "summarized" })
    );
}

#[test]
fn the_claude_code_route_sends_no_thinking_when_reasoning_is_unset() {
    let config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    let provider = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let details = acp::model_details(&"claude-haiku-4-5".parse().unwrap());
    assert_eq!(details.reasoning, None);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };
    let body = provider.request_value(&details, query).unwrap();

    assert!(body.get("thinking").is_none(), "{body}");
}

#[test(tokio::test)]
async fn a_refused_credential_still_fails_the_lookup() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/v1/models/claude-opus-4-5");
            then.status(401).json_body(serde_json::json!({
                "type": "error",
                "error": { "type": "authentication_error", "message": "invalid x-api-key" },
            }));
        })
        .await;
    let provider = provider_at(&server);

    let result = provider
        .model_details(&"claude-opus-4-5".parse().unwrap())
        .await;

    assert!(
        result.is_err(),
        "expected the refusal to fail, got {result:?}"
    );
}

/// A query looks the model up before it sends the turn's first request, both
/// through one provider.
/// The lookup has no event stream to report a skipped credential on, so the
/// request still reports it.
#[test(tokio::test)]
async fn a_credential_skipped_during_the_model_lookup_is_reported_by_the_request() {
    let server = MockServer::start_async().await;
    let mut config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    config.base_url = server.base_url();
    config.auth = vec![
        "api_key:work".parse().unwrap(),
        "api_key:personal".parse().unwrap(),
    ];
    config.api_key_env = ApiKeyEnv::Many(BTreeMap::from([
        (
            "work".to_owned(),
            "JP_TEST_ANTHROPIC_NOTICE_KEY_UNSET".into(),
        ),
        (
            "personal".to_owned(),
            if cfg!(windows) { "USERNAME" } else { "USER" }.into(),
        ),
    ]));
    let mut provider = Anthropic::with_credential(&config, Credential::ApiKey("unused".to_owned()));
    provider.fixed_credential = None;

    let model = provider
        .model_details(&"claude-opus-4-5".parse().unwrap())
        .await
        .unwrap();
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    // The mock server answers the request itself with a 404. The notice is
    // yielded before the request is sent, so the failure does not matter here.
    let events: Vec<_> = provider
        .chat_completion_stream(&model, query)
        .await
        .unwrap()
        .collect()
        .await;

    let notices: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Ok(Event::Notice(notice)) => Some(notice.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(notices, [
        "skipping api_key:work: environment variable JP_TEST_ANTHROPIC_NOTICE_KEY_UNSET is not set"
    ]);
}

/// An SSE response that always truncates on `max_tokens`, which is the
/// condition that triggers a continuation request.
fn max_tokens_sse_body() -> String {
    [
        r"event: message_start",
        r#"data: {"type":"message_start","message":{"model":"claude-test","id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        "",
        r"event: content_block_start",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "",
        r"event: content_block_delta",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"and on and on"}}"#,
        "",
        r"event: content_block_stop",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "",
        r"event: message_delta",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens","stop_sequence":null},"usage":{"input_tokens":1,"output_tokens":1}}"#,
        "",
        r"event: message_stop",
        r#"data: {"type":"message_stop"}"#,
        "",
    ]
    .join("\n")
}

/// A model that truncates on every request must stop chaining once the
/// continuation budget is spent, rather than continuing forever.
///
/// This drives the real `call` -> `chain` -> `call` recursion against a server
/// that always answers `max_tokens`, so it fails if the budget stops being
/// decremented or a continuation is handed the original budget.
#[test(tokio::test)]
async fn chaining_is_bounded_by_the_continuation_budget() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(max_tokens_sse_body());
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![types::Message {
            role: types::MessageRole::User,
            content: types::MessageContentList(vec![types::MessageContent::Text(
                "go on then".into(),
            )]),
        }])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let events: Vec<_> = call(
        client,
        request,
        MAX_CHAIN_DEPTH,
        false,
        None,
        quota::QuotaWatch::new(None, None),
    )
    .collect()
    .await;

    assert!(
        events.iter().all(std::result::Result::is_ok),
        "the chain should end cleanly, got: {events:?}"
    );

    // One initial request plus MAX_CHAIN_DEPTH continuations. An off-by-one in
    // the budget shows up here as a different count; a budget that never
    // decrements never stops.
    assert_eq!(
        endpoint.calls_async().await,
        usize::from(MAX_CHAIN_DEPTH) + 1,
        "a model that always truncates must exhaust the continuation budget and stop"
    );
}

/// A response that reports a spent allowance must not chain.
///
/// The continuation would run on the client already built for that credential,
/// billing paid extra usage against a profile the same response just had JP
/// mark spent.
/// The turn ends at `max_tokens` instead.
#[test(tokio::test)]
async fn a_spent_window_stops_the_continuation() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .header("anthropic-ratelimit-unified-status", "rejected")
                .body(max_tokens_sse_body());
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![types::Message {
            role: types::MessageRole::User,
            content: types::MessageContentList(vec![types::MessageContent::Text(
                "go on then".into(),
            )]),
        }])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let events: Vec<_> = call(
        client,
        request,
        MAX_CHAIN_DEPTH,
        false,
        None,
        quota::QuotaWatch::new(None, None),
    )
    .collect()
    .await;

    assert!(
        events.iter().all(std::result::Result::is_ok),
        "the turn should end cleanly, got: {events:?}"
    );

    // The budget was `MAX_CHAIN_DEPTH`, so without the spent-window check this
    // is `MAX_CHAIN_DEPTH + 1` requests, each billed as extra usage.
    assert_eq!(
        endpoint.calls_async().await,
        1,
        "a spent allowance must not be chained against"
    );
}

/// A response that reports a spent allowance must not trigger a forced-tool
/// retry either.
///
/// The retry would run on the same client, so every escalating nudge is another
/// request billed as extra usage against a profile JP has just marked spent.
/// The turn ends without the tool, and a notice says so.
#[test(tokio::test)]
async fn a_spent_window_stops_the_forced_tool_retry() {
    // The trailing blank line dispatches `message_stop`, which is what finishes
    // a turn that did not stop on `max_tokens`.
    let completed_without_tool = max_tokens_sse_body().replace("max_tokens", "end_turn") + "\n";

    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .header("anthropic-ratelimit-unified-status", "rejected")
                .body(completed_without_tool);
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![types::Message {
            role: types::MessageRole::User,
            content: types::MessageContentList(vec![types::MessageContent::Text(
                "call the tool".into(),
            )]),
        }])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let fallback = ForcedToolFallback {
        tool_choice: types::ToolChoice::any(),
        strategy: ForceStrategy::EscalatingNudge {
            remaining: SOFT_FORCE_MAX_RETRIES,
        },
    };

    let events: Vec<Event> = call(
        client,
        request,
        0,
        false,
        Some(fallback),
        quota::QuotaWatch::new(None, None),
    )
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect::<std::result::Result<_, _>>()
    .expect("the turn should end cleanly");

    // Without the spent-window check, each of the `SOFT_FORCE_MAX_RETRIES`
    // nudges is another request.
    assert_eq!(
        endpoint.calls_async().await,
        1,
        "a spent allowance must not be retried against"
    );

    let tail: Vec<_> = events.iter().rev().take(2).rev().collect();
    assert_matches!(
        tail.as_slice(),
        [Event::Notice(notice), Event::Finished(FinishReason::Completed)]
            if notice == "the model did not call the required tool; not retrying, since the \
                           subscription window is spent and a retry would be billed as extra usage"
    );
}

/// A response assembled from continuation requests emits `ResponseStart` only
/// once, regardless of how many requests the chain sends.
///
/// The output limit resets at each `ResponseStart`, so emitting one per
/// continuation would allow a truncating model to stream up to the limit on
/// every continuation.
#[test(tokio::test)]
async fn a_continuation_chain_starts_one_response() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(max_tokens_sse_body());
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![types::Message {
            role: types::MessageRole::User,
            content: types::MessageContentList(vec![types::MessageContent::Text(
                "go on then".into(),
            )]),
        }])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let events: Vec<Event> = call(
        client,
        request,
        MAX_CHAIN_DEPTH,
        false,
        None,
        quota::QuotaWatch::new(None, None),
    )
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect::<std::result::Result<_, _>>()
    .expect("the chain should end cleanly");

    // The chain must actually have sent continuations, or a single
    // `ResponseStart` proves nothing.
    assert_eq!(
        endpoint.calls_async().await,
        usize::from(MAX_CHAIN_DEPTH) + 1
    );
    assert_eq!(events.first(), Some(&Event::ResponseStart));
    assert_eq!(
        events
            .iter()
            .filter(|event| **event == Event::ResponseStart)
            .count(),
        1,
        "got: {events:?}"
    );
}

/// A forced-tool retry is a new generation, not a continuation of the response
/// that failed to call the tool, so each retry starts a response of its own.
#[test(tokio::test)]
async fn each_forced_tool_retry_starts_a_new_response() {
    // The trailing blank line dispatches `message_stop`, which is what finishes
    // a turn that did not stop on `max_tokens`.
    let completed_without_tool = max_tokens_sse_body().replace("max_tokens", "end_turn") + "\n";

    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(200)
                .header("content-type", "text/event-stream; charset=utf-8")
                .body(completed_without_tool);
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![types::Message {
            role: types::MessageRole::User,
            content: types::MessageContentList(vec![types::MessageContent::Text(
                "call the tool".into(),
            )]),
        }])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let fallback = ForcedToolFallback {
        tool_choice: types::ToolChoice::any(),
        strategy: ForceStrategy::EscalatingNudge {
            remaining: SOFT_FORCE_MAX_RETRIES,
        },
    };

    let events: Vec<Event> = call(
        client,
        request,
        0,
        false,
        Some(fallback),
        quota::QuotaWatch::new(None, None),
    )
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect::<std::result::Result<_, _>>()
    .expect("the turn should end cleanly");

    let requests = usize::from(SOFT_FORCE_MAX_RETRIES) + 1;
    assert_eq!(endpoint.calls_async().await, requests);
    assert_eq!(events.first(), Some(&Event::ResponseStart));
    assert_eq!(
        events
            .iter()
            .filter(|event| **event == Event::ResponseStart)
            .count(),
        requests,
        "got: {events:?}"
    );
}

/// A thinking block the API refuses is a request-validation failure, so it is
/// answered at admission rather than on the stream.
///
/// Drives a real 400 through `call`: a stale signature must produce the notice,
/// patch and retry that let the caller rebuild its history, not a terminal
/// error the user cannot act on.
#[test(tokio::test)]
async fn a_rejected_thinking_block_is_repaired_at_admission() {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST).path("/v1/messages");
            then.status(400)
                .header("content-type", "application/json")
                .body(
                    r#"{"type":"error","error":{"type":"invalid_request_error","message":"messages.1.content.0: Invalid `signature` in `thinking` block"}}"#,
                );
        })
        .await;

    let mut builder = Client::builder();
    builder
        .api_key("test-key")
        .base_url(server.base_url())
        .version("2023-06-01");
    let client = builder.build().expect("a client for the mock server");

    let request = types::CreateMessagesRequestBuilder::default()
        .model("claude-test".to_owned())
        .messages(vec![
            types::Message {
                role: types::MessageRole::User,
                content: types::MessageContentList(vec![types::MessageContent::Text(
                    "hello".into(),
                )]),
            },
            types::Message {
                role: types::MessageRole::Assistant,
                content: types::MessageContentList(vec![types::MessageContent::Thinking(
                    types::Thinking {
                        thinking: "deep thought".to_owned(),
                        signature: Some("sig_1".to_owned()),
                    },
                )]),
            },
        ])
        .max_tokens(16)
        .stream(true)
        .build()
        .expect("a valid request");

    let events: Vec<Event> = call(
        client,
        request,
        0,
        false,
        None,
        quota::QuotaWatch::new(None, None),
    )
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect::<std::result::Result<_, _>>()
    .expect("a rejected thinking block is repaired, not reported");

    assert_eq!(endpoint.calls_async().await, 1);
    assert_eq!(
        events.len(),
        3,
        "expected a notice, a patch and a retry, got: {events:?}"
    );
    assert_eq!(
        events[0],
        Event::Notice(
            "Anthropic rejected earlier reasoning because its signature is invalid. Retrying \
             without 1 reasoning block; later requests omit that reasoning too, and the model may \
             redo it."
                .to_owned()
        )
    );
    assert_matches!(&events[1], Event::Patch(patches) if patches.len() == 1);
    assert_matches!(events[2], Event::Finished(FinishReason::Retry));
}

mod prefix_mismatch {
    use jp_config::providers::llm::LlmProviderConfig;
    use jp_conversation::event::ToolCallResponse;
    use jp_test::mock::Vcr;
    use jp_tool::ToolDocs;
    use test_log::test;

    use super::*;
    use crate::{
        event::{EventMatcher, EventPatch, record_patches},
        provider::{DynProvider, tests::test_support::provider_test_support},
        tests::test_support::{ProviderTestMode, fixture_dir},
    };

    // Claude Fable 5.2 decides per request whether to think, and answers a
    // simple question without a thinking block. Every test here needs signed
    // thinking in its first two answers, so those prompts are multi-step
    // problems that end with the phrase Anthropic documents for encouraging
    // thinking on a turn.
    //
    // See: <https://platform.claude.com/docs/en/build-with-claude/adaptive-thinking>
    const FIRST_PROMPT: &str = "A clock loses 7 minutes every 3 hours. It is set correctly at \
                                08:00 on Monday. What time does it show at 17:30 on Wednesday? \
                                Please think hard before responding.";
    const SECOND_PROMPT: &str = "A second clock gains 4 minutes every 5 hours and is set \
                                 correctly at the same moment. How many minutes apart do the two \
                                 clocks read at 17:30 on Wednesday? Please think hard before \
                                 responding.";
    const THIRD_PROMPT: &str = "Which of the two clocks is closer to the real time at that moment?";

    /// `SECOND_PROMPT` with one number changed, standing in for an edit to a
    /// message the model already answered.
    const SECOND_PROMPT_EDITED: &str = "A second clock gains 6 minutes every 5 hours and is set \
                                        correctly at the same moment. How many minutes apart do \
                                        the two clocks read at 17:30 on Wednesday? Please think \
                                        hard before responding.";

    const FABLE_5_2: &str = "claude-fable-5-2";
    const OPUS_5_5: &str = "claude-opus-5-5";
    const SONNET_5_5: &str = "claude-sonnet-5-5";

    const DROP_BLOCK: Option<types::PrefixMismatchBehavior> =
        Some(types::PrefixMismatchBehavior::DropBlock);
    const ERROR: Option<types::PrefixMismatchBehavior> = Some(types::PrefixMismatchBehavior::Error);

    /// The part of a request that precedes its messages.
    #[derive(Default)]
    struct Prefix {
        system_prompt: Option<&'static str>,
        tools: Vec<ToolDefinition>,
    }

    /// A tool taking one `city` argument, which no prompt in this module gives
    /// the model a reason to call.
    fn city_tool(name: &str, summary: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.to_owned(),
            docs: ToolDocs {
                summary: Some(summary.to_owned()),
                ..ToolDocs::default()
            },
            parameters: json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"],
                "additionalProperties": false,
            }),
        }
    }

    /// A model JP does not know to have preserved thinking, such as a model
    /// absent from the override table.
    ///
    /// Requests then carry no `block_binding`, so a thinking block that fails
    /// the prefix check is rejected and repaired by `thinking_repair`.
    const NO_BINDING: Option<types::PrefixMismatchBehavior> = None;

    /// Run `scenario` against `model` on the API route, recording or replaying
    /// cassette `name`, and return its output.
    ///
    /// `binding` sets the `prefix_mismatch_behavior` sent in requests.
    /// [`NO_BINDING`] removes `PRESERVED_THINKING` from `model.features`
    /// instead.
    ///
    /// The cassette records each request's `anthropic-beta` header, so a replay
    /// fails when the provider sends different beta features.
    async fn recorded<T, F, Fut>(
        name: &str,
        model: &str,
        binding: Option<types::PrefixMismatchBehavior>,
        scenario: F,
    ) -> std::result::Result<T, Box<dyn std::error::Error>>
    where
        F: FnOnce(Box<dyn DynProvider>, ModelDetails) -> Fut,
        Fut: Future<Output = T>,
    {
        let mut model = table_details(&model.parse().unwrap()).unwrap();
        if binding.is_none() {
            model
                .features
                .retain(|feature| *feature != PRESERVED_THINKING);
        }

        let route = provider_test_support(PROVIDER).api();
        let mut config = LlmProviderConfig::default();
        let vcr = Vcr::new(route.base_url(&config))
            .with_fixture_suffix(&fixture_dir(PROVIDER, ProviderTestMode::Api));

        let mut output = None;
        let slot = &mut output;
        vcr.cassette(
            name,
            |rule| {
                rule.record_request_header("anthropic-beta").filter(|when| {
                    when.any_request();
                });
            },
            |recording, url| async move {
                route.set_base_url(&mut config, url);
                if !recording {
                    route.use_replay_credentials(&mut config);
                }
                // `Anthropic::new` is what `get_provider` calls for this
                // provider.
                let mut provider =
                    Anthropic::new(&config.anthropic).unwrap_or_else(|error| panic!("{error}"));
                if let Some(binding) = binding {
                    provider = provider.with_prefix_mismatch(binding);
                }

                *slot = Some(scenario(Box::new(provider), model).await);

                vec![]
            },
        )
        .await?;

        Ok(output.expect("the scenario ran"))
    }

    /// Return the `input_transformations` list from each streamed response in
    /// cassette `name`, in request order.
    ///
    /// The provider logs these and yields no event for them, so the recorded
    /// responses are the only place a test can read what the API reported.
    /// A response that carries no list is an empty entry.
    fn recorded_input_transformations(name: &str) -> Vec<Vec<types::InputTransformation>> {
        reported_input_transformations(name)
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()
    }

    /// Return the `input_transformations` list from each streamed response in
    /// cassette `name`, in request order, or `None` when a response omits the
    /// field.
    ///
    /// The API only reports the list on a request with the
    /// `thinking-binding-controls-2026-08-01` beta header, so an empty list
    /// means the API checked every replayed block and none failed, whereas
    /// `None` means the response omitted the field.
    fn reported_input_transformations(name: &str) -> Vec<Option<Vec<types::InputTransformation>>> {
        let path = jp_test::fixtures_dir()
            .join(fixture_dir(PROVIDER, ProviderTestMode::Api))
            .join(format!("{name}.yml"));
        let cassette = Yaml::load_from_str(&std::fs::read_to_string(path).unwrap()).unwrap();

        cassette
            .iter()
            .filter_map(|exchange| {
                exchange
                    .as_mapping_get("then")
                    .and_then(|then| then.as_mapping_get("body"))
                    .and_then(Yaml::as_str)
            })
            .map(|body| {
                body.lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .filter_map(|data| serde_json::from_str(data).ok())
                    .filter_map(|event| {
                        block_binding::input_transformations(&event).map(<[_]>::to_vec)
                    })
                    .next_back()
            })
            .collect()
    }

    /// A `thinking_dropped` entry with `reason` for the block at `path`.
    fn dropped(path: &str, reason: &str) -> types::InputTransformation {
        types::InputTransformation {
            kind: "thinking_dropped".to_owned(),
            reason: Some(reason.to_owned()),
            path: Some(path.to_owned()),
        }
    }

    /// Create an empty conversation for `model` configured with `XHigh`
    /// reasoning effort so Claude Fable 5.2 emits thinking blocks reliably.
    fn thinking_stream(model: &ModelDetails) -> ConversationStream {
        TestRequest::chat(PROVIDER)
            .model(model.id.clone())
            .reasoning(Some(PartialReasoningConfig::Custom(
                PartialCustomReasoningConfig {
                    effort: Some(ReasoningEffort::XHigh),
                    exclude: Some(false),
                },
            )))
            .as_thread()
            .expect("a chat request carries a thread")
            .events
            .clone()
    }

    /// Send `stream` to `provider` under `prefix`, and append the content of
    /// the response to `stream`.
    ///
    /// Returns every event of the response, including non-content events:
    /// notices, patches, and the finish reason.
    async fn send(
        provider: &dyn DynProvider,
        model: &ModelDetails,
        prefix: &Prefix,
        stream: &mut ConversationStream,
    ) -> Vec<Event> {
        let query = ChatQuery {
            thread: Thread {
                system_prompt: prefix.system_prompt.map(str::to_owned),
                sections: vec![],
                events: stream.clone(),
            },
            tools: prefix.tools.clone(),
            tool_choice: ToolChoice::default(),
            truncation: Truncation::default(),
        };

        let events: Vec<Event> = provider
            .chat_completion_stream(model, query)
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();

        let mut builder = EventBuilder::new();
        for event in events.clone() {
            match event {
                Event::Part {
                    index,
                    part,
                    metadata,
                } => builder.handle_part(index, part, metadata),
                Event::Flush { index, metadata } => {
                    let flushed = builder
                        .handle_flush(index, metadata)
                        .expect("tool call arguments are a JSON object");
                    stream.extend(flushed);
                }
                Event::Finished(_) => stream.extend(builder.drain()),
                _ => {}
            }
        }

        events
    }

    /// Ask `prompt` and return the thinking signatures of the answer.
    ///
    /// Panics unless the answer completes without a tool call and carries
    /// signed thinking.
    async fn ask(
        provider: &dyn DynProvider,
        model: &ModelDetails,
        prefix: &Prefix,
        stream: &mut ConversationStream,
        prompt: &str,
    ) -> Vec<String> {
        let signed_before = thinking_signatures(stream).len();

        stream.extend([ConversationEvent::from(ChatRequest::from(prompt))]);
        let events = send(provider, model, prefix, stream).await;
        assert_eq!(
            events.last(),
            Some(&Event::Finished(FinishReason::Completed)),
            "the answer to {prompt:?} must complete, got: {events:?}"
        );

        // A tool call also finishes as completed, and would leave the
        // conversation waiting for a tool result no test here supplies.
        assert!(
            stream
                .iter()
                .all(|event| !matches!(event.kind, EventKind::ToolCallRequest(_))),
            "the answer to {prompt:?} must not call a tool, got: {events:?}"
        );

        let signatures = thinking_signatures(stream).split_off(signed_before);
        assert!(
            !signatures.is_empty(),
            "the answer to {prompt:?} must carry signed thinking, got: {events:?}"
        );

        signatures
    }

    /// The Anthropic thinking signatures on `stream`'s events, in order.
    fn thinking_signatures(stream: &ConversationStream) -> Vec<String> {
        stream
            .iter()
            .filter_map(|event| event.metadata.get(THINKING_SIGNATURE_KEY))
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// Replace the second prompt in `stream` with [`SECOND_PROMPT_EDITED`].
    ///
    /// This invalidates the prefix for the second answer's thinking while
    /// leaving the first answer's prefix unchanged.
    fn edit_second_prompt(stream: &mut ConversationStream) {
        let second_prompt = stream
            .iter_mut()
            .filter_map(ConversationEvent::as_chat_request_mut)
            .nth(1)
            .expect("the second prompt");

        second_prompt.content = SECOND_PROMPT_EDITED.to_owned();
    }

    /// Extract the patches from a repair response.
    ///
    /// Panics unless `events` is a notice, one patch set, and a retry.
    fn repair_patches(events: &[Event]) -> &[EventPatch] {
        let [
            Event::Notice(_),
            Event::Patch(patches),
            Event::Finished(FinishReason::Retry),
        ] = events
        else {
            panic!("expected a notice, a patch and a retry, got: {events:?}");
        };

        patches
    }

    /// Return the thinking signatures stripped by `patches`, in order.
    fn stripped_signatures(patches: &[EventPatch]) -> Vec<&str> {
        patches
            .iter()
            .map(|patch| {
                let EventMatcher::MetadataValue { value, .. } = &patch.matcher;
                value.as_str()
            })
            .collect()
    }

    /// Records what Claude Fable 5.2 does when content between two answers
    /// changes after both were produced.
    ///
    /// The second answer's thinking follows the edited prompt, so the API
    /// rejects it; the first answer's thinking precedes the edit and stays
    /// valid.
    /// The repair must strip the second answer's thinking only, and the API
    /// must accept the retry that still carries the first answer's thinking.
    #[test(tokio::test)]
    async fn test_prefix_mismatch_keeps_thinking_before_the_named_block() -> Result {
        recorded(
            function_name!(),
            FABLE_5_2,
            NO_BINDING,
            |provider, model| async move {
                let provider = provider.as_ref();
                let prefix = Prefix::default();
                let mut stream = thinking_stream(&model);

                let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                let second_answer =
                    ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;

                edit_second_prompt(&mut stream);

                stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
                let rejected = send(provider, &model, &prefix, &mut stream).await;
                let patches = repair_patches(&rejected);
                assert_eq!(stripped_signatures(patches), second_answer);
                assert_eq!(record_patches(&mut stream, patches), second_answer.len());

                // The retry request is built from the projected stream, which must
                // still carry the first answer's signature.
                let mut projected = stream.clone();
                projected.apply_projection();
                assert_eq!(thinking_signatures(&projected), first_answer);

                let retried = send(provider, &model, &prefix, &mut stream).await;
                assert_eq!(
                    retried.last(),
                    Some(&Event::Finished(FinishReason::Completed)),
                    "the retry that keeps the first answer's thinking must be accepted, got: \
                     {retried:?}"
                );
            },
        )
        .await
    }

    /// Records what Claude Fable 5.2 does when the system prompt changes after
    /// two answers were produced under it.
    ///
    /// `system` precedes every message, so the change invalidates both answers'
    /// thinking.
    /// The repair must strip all of it in one round, and the API must accept
    /// the retry.
    #[test(tokio::test)]
    async fn test_prefix_mismatch_after_a_system_prompt_change() -> Result {
        recorded(
            function_name!(),
            FABLE_5_2,
            NO_BINDING,
            |provider, model| async move {
                let provider = provider.as_ref();
                let mut prefix = Prefix {
                    system_prompt: Some("You are a careful assistant. Show your working."),
                    tools: vec![],
                };
                let mut stream = thinking_stream(&model);

                let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                let second_answer =
                    ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;
                let both_answers = [first_answer, second_answer].concat();

                prefix.system_prompt = Some(
                    "You are a careful assistant. Show your working, and keep your answers short.",
                );

                stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
                let rejected = send(provider, &model, &prefix, &mut stream).await;
                let patches = repair_patches(&rejected);
                assert_eq!(stripped_signatures(patches), both_answers);
                assert_eq!(record_patches(&mut stream, patches), both_answers.len());

                // The retry request is built from the projected stream, which must
                // carry no thinking.
                let mut projected = stream.clone();
                projected.apply_projection();
                assert_eq!(thinking_signatures(&projected), Vec::<String>::new());

                let retried = send(provider, &model, &prefix, &mut stream).await;
                assert_eq!(
                    retried.last(),
                    Some(&Event::Finished(FinishReason::Completed)),
                    "the retry without thinking must be accepted, got: {retried:?}"
                );
            },
        )
        .await
    }

    /// Records what Claude Fable 5.2 does when a tool is added after two
    /// answers were produced.
    ///
    /// `tools` precedes every message, so the added tool invalidates both
    /// answers' thinking.
    /// The repair must strip all of it in one round, and the API must accept
    /// the retry.
    #[test(tokio::test)]
    async fn test_prefix_mismatch_after_a_tool_is_added() -> Result {
        recorded(
            function_name!(),
            FABLE_5_2,
            NO_BINDING,
            |provider, model| async move {
                let provider = provider.as_ref();
                let mut prefix = Prefix {
                    system_prompt: None,
                    tools: vec![city_tool(
                        "get_weather",
                        "Get the current weather in a city.",
                    )],
                };
                let mut stream = thinking_stream(&model);

                let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                let second_answer =
                    ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;
                let both_answers = [first_answer, second_answer].concat();

                prefix
                    .tools
                    .push(city_tool("get_population", "Get the population of a city."));

                stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
                let rejected = send(provider, &model, &prefix, &mut stream).await;
                let patches = repair_patches(&rejected);
                assert_eq!(stripped_signatures(patches), both_answers);
                assert_eq!(record_patches(&mut stream, patches), both_answers.len());

                // The retry request is built from the projected stream, which must
                // carry no thinking.
                let mut projected = stream.clone();
                projected.apply_projection();
                assert_eq!(thinking_signatures(&projected), Vec::<String>::new());

                let retried = send(provider, &model, &prefix, &mut stream).await;
                assert_eq!(
                    retried.last(),
                    Some(&Event::Finished(FinishReason::Completed)),
                    "the retry without thinking must be accepted, got: {retried:?}"
                );
            },
        )
        .await
    }

    /// Records what Claude Fable 5.2 does with `drop_block` when a prompt
    /// between two answers changes after both were produced.
    ///
    /// The API must answer the request, with no repair, and report the second
    /// answer's thinking as dropped.
    /// The first answer's thinking precedes the edit and must not be listed.
    #[test(tokio::test)]
    async fn test_drop_block_answers_after_an_edited_message() -> Result {
        let name = function_name!();
        recorded(name, FABLE_5_2, DROP_BLOCK, |provider, model| async move {
            let provider = provider.as_ref();
            let prefix = Prefix::default();
            let mut stream = thinking_stream(&model);

            let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
            let second_answer = ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;
            let both_answers = [first_answer, second_answer].concat();

            edit_second_prompt(&mut stream);

            stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
            let answered = send(provider, &model, &prefix, &mut stream).await;
            assert_eq!(
                answered.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the request must be answered, got: {answered:?}"
            );
            assert!(
                answered
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "a dropped block must not be repaired or reported, got: {answered:?}"
            );

            // The API drops the blocks from one request. The conversation keeps
            // them, so a request that matches again sends them.
            let stored = thinking_signatures(&stream);
            assert_eq!(stored[..both_answers.len()], both_answers);
        })
        .await?;

        // Each answer is one thinking block followed by text, so the second
        // answer's thinking is the first block of the fourth message.
        assert_eq!(recorded_input_transformations(name), vec![
            vec![],
            vec![],
            vec![dropped("messages.3.content.0", "prefix_binding_mismatch")],
        ]);

        Ok(())
    }

    fn reasoning(reasoning: PartialReasoningConfig) -> jp_config::PartialAppConfig {
        let mut delta = jp_config::PartialAppConfig::empty();
        delta.assistant.model.parameters.reasoning = Some(reasoning);
        delta
    }

    /// Records what Claude Sonnet 5.5 does when the system prompt changes,
    /// reasoning is turned off, and reasoning is then turned back on.
    ///
    /// With reasoning off, the request sends `thinking: between_tools`, which
    /// cannot carry `block_binding`.
    /// The earlier turns' thinking blocks are bound to the previous system
    /// prompt, so the reasoning-off request must omit them to succeed without a
    /// rejection and repair.
    ///
    /// When reasoning is turned back on, the request replays those thinking
    /// blocks, and `drop_block` causes the API to drop them and complete the
    /// response.
    #[test(tokio::test)]
    async fn test_thinking_off_after_a_system_prompt_change() -> Result {
        let name = function_name!();
        let (both_answers, off, on, stored) =
            recorded(name, SONNET_5_5, DROP_BLOCK, |provider, model| async move {
                let provider = provider.as_ref();
                let mut prefix = Prefix {
                    system_prompt: Some("You are a careful assistant. Show your working."),
                    tools: vec![],
                };
                let mut stream = thinking_stream(&model);

                let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                let second_answer =
                    ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;

                prefix.system_prompt = Some(
                    "You are a careful assistant. Show your working, and keep your answers short.",
                );
                stream.add_config_delta(reasoning(PartialReasoningConfig::Off));
                stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
                let off = send(provider, &model, &prefix, &mut stream).await;

                stream.add_config_delta(reasoning(PartialReasoningConfig::Custom(
                    PartialCustomReasoningConfig {
                        effort: Some(ReasoningEffort::XHigh),
                        exclude: Some(false),
                    },
                )));
                stream.extend([ConversationEvent::from(ChatRequest::from(
                    "By how many minutes is the other clock off from the real time?",
                ))]);
                let on = send(provider, &model, &prefix, &mut stream).await;

                (
                    [first_answer, second_answer].concat(),
                    off,
                    on,
                    thinking_signatures(&stream),
                )
            })
            .await?;

        for (request, events) in [("reasoning off", &off), ("reasoning on", &on)] {
            assert_eq!(
                events.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the request with {request} must be answered, got: {events:?}"
            );
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "the request with {request} must not be repaired, got: {events:?}"
            );
        }

        // The stored conversation keeps the earlier thinking blocks so the
        // reasoning-on request replays them.
        assert_eq!(stored[..both_answers.len()], both_answers);

        // The reasoning-off request sends the beta header without a
        // `block_binding`, so the response includes an empty
        // `input_transformations` list (no block failed the prefix check).
        assert_eq!(reported_input_transformations(name)[2], Some(vec![]));

        // Each answer is one thinking block followed by text. The answer with
        // reasoning off is text only, so the reasoning-on request drops
        // exactly the two earlier blocks bound to the previous system prompt.
        assert_eq!(recorded_input_transformations(name), vec![
            vec![],
            vec![],
            vec![],
            vec![
                dropped("messages.1.content.0", "prefix_binding_mismatch"),
                dropped("messages.3.content.0", "prefix_binding_mismatch"),
            ],
        ]);

        Ok(())
    }

    /// Answer every tool call in `stream` that has no response yet.
    ///
    /// Paris is raining; every other city is sunny.
    /// Returns the number of calls answered.
    fn answer_tool_calls(stream: &mut ConversationStream) -> usize {
        let answered: Vec<String> = stream
            .iter()
            .filter_map(|event| event.as_tool_call_response())
            .map(|response| response.id.clone())
            .collect();

        let responses: Vec<ConversationEvent> = stream
            .iter()
            .filter_map(|event| event.as_tool_call_request())
            .filter(|request| !answered.contains(&request.id))
            .map(|request| {
                let raining = request.arguments.get("city") == Some(&json!("Paris"));
                let weather = if raining {
                    "Raining, 12 degrees."
                } else {
                    "Sunny, 20 degrees."
                };

                ConversationEvent::now(ToolCallResponse {
                    id: request.id.clone(),
                    result: Ok(weather.to_owned()),
                })
            })
            .collect();

        let count = responses.len();
        stream.extend(responses);
        count
    }

    /// Records what Claude Sonnet 5.5 does when reasoning is turned off in the
    /// middle of a turn.
    ///
    /// The turn starts with reasoning enabled, so the model thinks with earlier
    /// turns' thinking blocks in the prefix and calls a tool.
    /// The follow-up request with the tool result has reasoning disabled: it
    /// keeps the current turn's thinking block and omits the earlier turns'
    /// thinking blocks that preceded it.
    /// That request must succeed without a rejection or repair, and its
    /// response must include an empty `input_transformations` list, confirming
    /// the kept block passes the prefix check even though earlier thinking
    /// blocks were omitted.
    /// An HTTP 200 alone does not prove this because Sonnet 5.5 can still
    /// answer when a block fails the check.
    ///
    /// The prefix is unchanged throughout, so every earlier block is still
    /// valid, and only the omission could cause the kept block to fail.
    ///
    /// JP does not change reasoning settings between a tool call and its
    /// result; this test injects a mid-turn config delta to verify the API's
    /// rule for omitted earlier blocks.
    #[test(tokio::test)]
    async fn test_thinking_off_keeps_the_thinking_of_the_turn_in_progress() -> Result {
        let name = function_name!();
        let (replayed, requests) =
            recorded(name, SONNET_5_5, DROP_BLOCK, |provider, model| async move {
                let provider = provider.as_ref();
                let prefix = Prefix {
                    system_prompt: Some("You are a careful assistant. Show your working."),
                    tools: vec![city_tool(
                        "get_weather",
                        "Get the current weather in a city.",
                    )],
                };
                let mut stream = thinking_stream(&model);

                ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;
                let before_turn = thinking_signatures(&stream).len();

                // The city to check depends on a calculation, so the model
                // thinks before it calls the tool. A request that only asks
                // for a tool call is answered without thinking.
                stream.extend([ConversationEvent::from(ChatRequest::from(
                    "A third clock loses 11 minutes every 4 hours and is set correctly at 06:00 \
                     on Monday. If it shows a time before 17:00 at 17:30 on Wednesday, I will be \
                     in Paris then; otherwise I will be in Lyon. Use get_weather to check the \
                     weather where I will be, then tell me whether to pack an umbrella. Please \
                     think hard before responding.",
                ))]);
                let mut requests = vec![send(provider, &model, &prefix, &mut stream).await];
                stream.add_config_delta(reasoning(PartialReasoningConfig::Off));

                // Number of signed thinking blocks from this turn replayed in
                // the last reasoning-off request.
                let mut replayed = 0;
                while requests.len() < 4 && answer_tool_calls(&mut stream) > 0 {
                    replayed = thinking_signatures(&stream).len() - before_turn;
                    requests.push(send(provider, &model, &prefix, &mut stream).await);
                }

                (replayed, requests)
            })
            .await?;

        assert!(
            requests.len() > 1 && replayed > 0,
            "the recording must think, call a tool, and send that thinking again with reasoning \
             off; re-record with a prompt that does, got: {requests:?}"
        );
        for events in &requests {
            assert_eq!(
                events.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "every request of the turn must be answered, got: {events:?}"
            );
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "no request of the turn may be repaired, got: {events:?}"
            );
        }

        assert_eq!(
            reported_input_transformations(name).last(),
            Some(&Some(vec![])),
            "the request with reasoning off must report that no block failed the prefix check"
        );

        Ok(())
    }

    /// Records what Claude Opus 5.5 does with `error` when a prompt between two
    /// answers changes after both were produced.
    ///
    /// With the setting unset, Opus 5.5 may answer such a request and read the
    /// outdated thinking.
    /// With `error` it must reject the request, naming the second answer's
    /// thinking, which is what makes a recorded test fail on a changed prefix.
    #[test(tokio::test)]
    async fn test_error_rejects_an_edited_message_on_opus_5_5() -> Result {
        recorded(
            function_name!(),
            OPUS_5_5,
            ERROR,
            |provider, model| async move {
                let provider = provider.as_ref();
                let prefix = Prefix::default();
                let mut stream = thinking_stream(&model);

                ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
                let second_answer =
                    ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;

                edit_second_prompt(&mut stream);

                stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
                let rejected = send(provider, &model, &prefix, &mut stream).await;
                assert_eq!(
                    stripped_signatures(repair_patches(&rejected)),
                    second_answer
                );
            },
        )
        .await
    }

    /// Records what Claude Opus 5.5 does with thinking that Claude Fable 5.2
    /// produced.
    ///
    /// Opus 5.5 cannot read Fable 5.2's thinking.
    /// The API must answer the request even with `error`, and report the block
    /// as dropped because of the model, not because of a changed prefix.
    #[test(tokio::test)]
    async fn test_model_switch_lists_the_earlier_thinking_as_dropped() -> Result {
        let name = function_name!();
        recorded(name, FABLE_5_2, ERROR, |provider, fable| async move {
            let provider = provider.as_ref();
            let prefix = Prefix::default();
            let mut stream = thinking_stream(&fable);

            ask(provider, &fable, &prefix, &mut stream, FIRST_PROMPT).await;

            let opus = table_details(&OPUS_5_5.parse().unwrap()).unwrap();
            stream.extend([ConversationEvent::from(ChatRequest::from(SECOND_PROMPT))]);
            let answered = send(provider, &opus, &prefix, &mut stream).await;
            assert_eq!(
                answered.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the request must be answered, got: {answered:?}"
            );
            assert!(
                answered
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "a dropped block must not be repaired or reported, got: {answered:?}"
            );
        })
        .await?;

        // The Fable 5.2 answer is one thinking block followed by text.
        assert_eq!(recorded_input_transformations(name), vec![vec![], vec![
            dropped("messages.1.content.0", "model_binding_mismatch")
        ],]);

        Ok(())
    }

    /// Records a fast-mode request to Claude Fable 5.2.
    ///
    /// Fast mode and the request's `block_binding` each need a beta header of
    /// their own, and the API must accept the request that carries both.
    #[test(tokio::test)]
    async fn test_fast_mode_carries_both_beta_headers() -> Result {
        recorded(
            function_name!(),
            FABLE_5_2,
            ERROR,
            |provider, model| async move {
                let provider = provider.as_ref();
                let prefix = Prefix::default();
                let mut stream = thinking_stream(&model);
                let mut fast = jp_config::PartialAppConfig::empty();
                fast.assistant.model.parameters.service_tier = Some(ServiceTier::Priority);
                stream.add_config_delta(fast);

                stream.extend([ConversationEvent::from(ChatRequest::from(
                    "What is 17 + 25?",
                ))]);
                let answered = send(provider, &model, &prefix, &mut stream).await;
                assert_eq!(
                    answered.last(),
                    Some(&Event::Finished(FinishReason::Completed)),
                    "the fast-mode request must be answered, got: {answered:?}"
                );
            },
        )
        .await
    }

    /// Truncate the text of the last answer in `stream` to half its characters.
    ///
    /// Simulates a stream that failed after thinking completed, leaving signed
    /// thinking and partial text.
    fn interrupt_last_answer(stream: &mut ConversationStream) {
        let message = stream
            .iter_mut()
            .filter_map(ConversationEvent::as_chat_response_mut)
            .filter_map(|response| match response {
                ChatResponse::Message { message } => Some(message),
                _ => None,
            })
            .next_back()
            .expect("the answer's text");

        let count = message.chars().count();
        *message = message.chars().take(count / 2).collect();
    }

    fn reasoning_count(stream: &ConversationStream) -> usize {
        stream
            .iter()
            .filter(|event| {
                event
                    .as_chat_response()
                    .is_some_and(ChatResponse::is_reasoning)
            })
            .count()
    }

    /// Records a continued response on Claude Fable 5.2 with
    /// `prefix_mismatch_behavior = "error"`, followed by two more turns.
    ///
    /// The interrupted response's thinking keeps its signature and is replayed
    /// after its original prompt.
    /// The continuation's thinking followed the unpersisted continue message,
    /// so it is stored without a signature and omitted from later requests.
    /// Every request must succeed without repair, and the API must report no
    /// dropped blocks.
    #[test(tokio::test)]
    async fn test_continued_response_keeps_later_requests_valid() -> Result {
        let name = function_name!();
        recorded(name, FABLE_5_2, ERROR, |provider, model| async move {
            let provider = provider.as_ref();
            let prefix = Prefix::default();
            let mut stream = thinking_stream(&model);

            let first_answer = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
            interrupt_last_answer(&mut stream);
            let reasoning_before = reasoning_count(&stream);

            let continued = send(provider, &model, &prefix, &mut stream).await;
            assert_eq!(
                continued.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the continuation must complete, got: {continued:?}"
            );
            // Verify the continuation produced reasoning; otherwise the
            // recording would not exercise signature stripping.
            assert!(
                reasoning_count(&stream) > reasoning_before,
                "the continuation must think, got: {continued:?}"
            );
            assert_eq!(thinking_signatures(&stream), first_answer);

            ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;

            stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
            let third = send(provider, &model, &prefix, &mut stream).await;
            assert_eq!(
                third.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the third turn must be answered, got: {third:?}"
            );
            assert!(
                [continued, third]
                    .iter()
                    .flatten()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "no request may be repaired"
            );
        })
        .await?;

        // The first turn, the continuation, the second turn, and the third
        // turn.
        assert_eq!(recorded_input_transformations(name), vec![vec![]; 4]);

        Ok(())
    }

    /// Remove the text of the last answer in `stream`, keeping its thinking.
    ///
    /// Simulates a stream that failed after thinking completed and before any
    /// other content was stored.
    fn truncate_last_answer_to_thinking(stream: &mut ConversationStream) {
        let text = stream.pop_while(|event| {
            matches!(event.as_chat_response(), Some(ChatResponse::Message { .. }))
        });

        assert!(!text.is_empty(), "the answer's text");
    }

    /// Records a restarted response on Claude Fable 5.2 with
    /// `prefix_mismatch_behavior = "error"`, followed by two more turns.
    ///
    /// Thinking from the failed attempt is the only stored content of the first
    /// response, so the next request repeats the first request and the response
    /// starts over.
    /// The restarted response was produced without thinking from the failed
    /// attempt before it, so the provider's patch removes the signature from
    /// that thinking block, and later requests replay only the restarted
    /// response.
    /// Every request must succeed without repair, and the API must report no
    /// dropped blocks.
    #[test(tokio::test)]
    async fn test_restarted_response_keeps_later_requests_valid() -> Result {
        let name = function_name!();
        recorded(name, FABLE_5_2, ERROR, |provider, model| async move {
            let provider = provider.as_ref();
            let prefix = Prefix::default();
            let mut stream = thinking_stream(&model);

            let failed_attempt = ask(provider, &model, &prefix, &mut stream, FIRST_PROMPT).await;
            truncate_last_answer_to_thinking(&mut stream);

            // The restarted request repeats the first request, and cassette
            // replay matches byte-identical requests to the first recorded
            // response. Setting `max_tokens` distinguishes the two requests.
            // It stays set for the rest of the conversation so every replayed
            // thinking block is produced under the same limit.
            let mut limit = jp_config::PartialAppConfig::empty();
            limit.assistant.model.parameters.max_tokens = Some(32_000);
            stream.add_config_delta(limit);

            let restarted = send(provider, &model, &prefix, &mut stream).await;
            assert_eq!(
                restarted.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the restarted response must complete, got: {restarted:?}"
            );

            let patches: Vec<EventPatch> = restarted
                .iter()
                .filter_map(|event| match event {
                    Event::Patch(patches) => Some(patches.clone()),
                    _ => None,
                })
                .flatten()
                .collect();
            assert_eq!(stripped_signatures(&patches), failed_attempt);
            assert_eq!(record_patches(&mut stream, &patches), failed_attempt.len());

            // Verify the restarted response produced signed thinking;
            // otherwise the next request would replay no thinking at all.
            let mut projected = stream.clone();
            projected.apply_projection();
            assert!(
                !thinking_signatures(&projected).is_empty(),
                "the restarted response must think, got: {restarted:?}"
            );

            ask(provider, &model, &prefix, &mut stream, SECOND_PROMPT).await;

            stream.extend([ConversationEvent::from(ChatRequest::from(THIRD_PROMPT))]);
            let third = send(provider, &model, &prefix, &mut stream).await;
            assert_eq!(
                third.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "the third turn must be answered, got: {third:?}"
            );
            assert!(
                third
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_) | Event::Patch(_))),
                "the third turn must not be repaired, got: {third:?}"
            );
            assert!(
                restarted
                    .iter()
                    .all(|event| !matches!(event, Event::Notice(_))),
                "the restarted response must not be repaired, got: {restarted:?}"
            );
        })
        .await?;

        // The first turn, its restart, the second turn, and the third turn.
        assert_eq!(reported_input_transformations(name), vec![Some(vec![]); 4]);

        Ok(())
    }
}

#[test]
fn chaining_stops_when_the_budget_is_exhausted() {
    let max_tokens = Event::Finished(FinishReason::MaxTokens);

    assert!(
        should_chain(&max_tokens, false, MAX_CHAIN_DEPTH),
        "the initial request may use its continuation budget"
    );
    assert!(
        should_chain(&max_tokens, false, 1),
        "the final remaining continuation may be used"
    );
    assert!(
        !should_chain(&max_tokens, false, 0),
        "an exhausted budget must terminate the response"
    );
    assert!(
        !should_chain(&max_tokens, true, MAX_CHAIN_DEPTH),
        "tool calls cannot be continued without their results"
    );
    assert!(
        !should_chain(
            &Event::Finished(FinishReason::Completed),
            false,
            MAX_CHAIN_DEPTH,
        ),
        "a completed response must not be continued"
    );
}

#[test(tokio::test)]
async fn test_request_chaining() -> Result {
    let mut request = TestRequest::chat(PROVIDER)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Absolute(1024.into())),
                exclude: Some(false),
            },
        )))
        .chat_request("Give me a 2000 word explainer about Kirigami-inspired parachutes");

    if let Some(details) = request.as_model_details_mut() {
        details.max_output_tokens = Some(1152);
    }

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// Records a live Fable 5 request that forces a tool call while reasoning is
/// active.
///
/// This is the combination the unit tests can only assert about in the
/// abstract: Anthropic rejects a forced `tool_choice` while thinking is on, and
/// Fable cannot turn thinking off, so the request must go out soft-forced
/// (`auto` plus a system nudge).
/// A wrong gate here is a hard 400.
#[test(tokio::test)]
async fn test_fable_5_forced_tool_soft_forces() -> Result {
    let id: ModelIdConfig = "anthropic/claude-fable-5".parse().unwrap();

    // Mirrors what `map_model` derives for Fable 5.
    let mut details = ModelDetails::empty(id.clone());
    details.context_window = Some(1_000_000);
    details.max_output_tokens = Some(128_000);
    details.reasoning = Some(ReasoningDetails::adaptive(true, true).always_on());
    details.structured_output = Some(true);
    details.features = vec![
        "interleaved-thinking",
        "context-editing",
        "adaptive-thinking",
    ];
    assert!(
        !details.supports_disabling_thinking(),
        "fixture must be unable to disable thinking"
    );

    let request = TestRequest::chat(PROVIDER)
        .model(id)
        .model_details(details)
        .enable_reasoning()
        .tool(
            "run_me",
            json!({
                "type": "object",
                "properties": { "foo": { "type": "string", "default": "foo" } },
                "required": []
            }),
        )
        .tool_choice_fn("run_me")
        .chat_request("Please run the tool, providing whatever arguments you want.");

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// Test that Opus 4.6 uses adaptive thinking mode with the effort parameter.
#[test(tokio::test)]
async fn test_opus_4_6_adaptive_thinking() -> Result {
    let mut request = TestRequest::chat(PROVIDER)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::High),
                exclude: Some(false),
            },
        )))
        .model("anthropic/claude-opus-4-6".parse().unwrap())
        .chat_request("What is 2 + 2?");

    // Configure model to use adaptive thinking (Opus 4.6 feature)
    if let Some(details) = request.as_model_details_mut() {
        details.reasoning = Some(ReasoningDetails::adaptive(false, true));
        details.features = vec!["adaptive-thinking"];
    }

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// Test Opus 4.6 with `Max` effort level (only supported on Opus 4.6).
#[test(tokio::test)]
async fn test_opus_4_6_max_effort() -> Result {
    let mut request = TestRequest::chat(PROVIDER)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Max),
                exclude: Some(false),
            },
        )))
        .model("anthropic/claude-opus-4-6".parse().unwrap())
        .chat_request("What is 2 + 2?");

    // Configure model to use adaptive thinking with max effort support (Opus 4.6 feature)
    if let Some(details) = request.as_model_details_mut() {
        details.reasoning = Some(ReasoningDetails::adaptive(false, true));
        details.features = vec!["adaptive-thinking"];
    }

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// A rate limit whose `Retry-After` is zero (or absent) must not pin the
/// backoff to zero: the retry layer honors `retry_after` verbatim, so a literal
/// zero turns the bounded retry budget into five back-to-back requests.
#[test]
fn test_zero_retry_after_falls_back_to_backoff() {
    let error = StreamError::from(rate_limit(Some(0), UnifiedRateLimit::default()));
    assert_eq!(error.kind, StreamErrorKind::RateLimit);
    assert_eq!(error.retry_after, None, "a zero hint must be dropped");
    assert!(error.is_retryable());

    // A real hint is preserved.
    let error = StreamError::from(rate_limit(Some(30), UnifiedRateLimit::default()));
    assert_eq!(error.retry_after, Some(Duration::from_secs(30)));

    // An absent hint stays absent.
    let error = StreamError::from(rate_limit(None, UnifiedRateLimit::default()));
    assert_eq!(error.retry_after, None);
}

/// A `429` carrying Anthropic's unified quota headers.
fn rate_limit(retry_after: Option<u64>, limits: UnifiedRateLimit) -> AnthropicError {
    AnthropicError::RateLimit {
        retry_after,
        limits,
    }
}

/// An API error envelope, as returned in a rejection body.
fn api_error(error_type: &str, message: &str) -> async_anthropic::errors::ApiError {
    async_anthropic::errors::ApiError {
        error_type: error_type.to_owned(),
        message: Some(message.to_owned()),
    }
}

#[test]
fn test_a_not_found_model_is_an_unknown_model() {
    let error = StreamError::from(AnthropicError::Api(api_error(
        "not_found_error",
        "model: claude-nonexistent",
    )));

    assert_eq!(error.kind, StreamErrorKind::UnknownModel);
    assert!(!error.is_retryable());
}

#[test]
fn test_a_not_found_route_is_not_an_unknown_model() {
    let error = StreamError::from(AnthropicError::Api(api_error(
        "not_found_error",
        "Not Found",
    )));

    assert_eq!(error.kind, StreamErrorKind::Other);
}

/// A spent usage window, ordinary throttling, and a rejected request
/// fingerprint (Phase 1, measured: body `"Error"`) all arrive as `429
/// rate_limit_error`.
///
/// Only the unified quota headers tell them apart.
/// Getting this wrong is expensive in one direction: treating an unexplained
/// 429 as exhaustion would cool the profile down and move the conversation onto
/// per-token billing over what may be our own bug.
#[test]
fn test_only_quota_headers_make_a_rate_limit_exhaustion() {
    // The measured fingerprint-rejection shape carries no quota headers, so
    // it stays a plain rate limit: retried in place, no cooldown, no
    // credential switch.
    let opaque = StreamError::from(rate_limit(None, UnifiedRateLimit::default()));
    assert_eq!(opaque.kind, StreamErrorKind::RateLimit);
    assert!(!opaque.needs_credential_switch());
    assert!(opaque.is_retryable());

    // A rejection naming the exhausted window is exhaustion: not retryable
    // in place, and it carries the scope and reset the cooldown needs.
    let exhausted = StreamError::from(rate_limit(Some(3600), UnifiedRateLimit {
        status: Some("rejected".to_owned()),
        representative_claim: Some("seven_day_opus".to_owned()),
        reset: Some(1_781_000_000),
        ..UnifiedRateLimit::default()
    }));
    assert_eq!(exhausted.kind, StreamErrorKind::SubscriptionExhausted);
    assert_eq!(exhausted.quota_scope.as_deref(), Some("seven_day_opus"));
    assert_eq!(
        exhausted.quota_reset,
        chrono::DateTime::from_timestamp(1_781_000_000, 0)
    );
    assert!(
        !exhausted.is_retryable(),
        "retrying the same credential cannot clear a usage window"
    );

    // Paid spillover being reported at all also marks a quota rejection,
    // even without a named window.
    let overage = StreamError::from(rate_limit(None, UnifiedRateLimit {
        overage_status: Some("rejected".to_owned()),
        ..UnifiedRateLimit::default()
    }));
    assert_eq!(overage.kind, StreamErrorKind::SubscriptionExhausted);
    assert_eq!(overage.quota_scope, None, "no window was named");

    // A status reporting the allowance as still available outranks a named
    // window: the request was refused for another reason, so there is
    // nothing to cool down and no credential to switch away from.
    let available = StreamError::from(rate_limit(None, UnifiedRateLimit {
        status: Some("allowed".to_owned()),
        representative_claim: Some("five_hour".to_owned()),
        ..UnifiedRateLimit::default()
    }));
    assert_eq!(available.kind, StreamErrorKind::RateLimit);
    assert!(!available.needs_credential_switch());
}

/// A refused credential cannot be fixed by retrying, and the shell needs to
/// know so it can mark the profile for re-login and move down the chain.
#[test]
fn test_auth_rejections_require_a_credential_switch() {
    for (status, error_type, message) in [
        (403, "permission_error", "OAuth token has been revoked"),
        (
            401,
            "authentication_error",
            "OAuth authentication is currently not allowed for this organization",
        ),
        (401, "authentication_error", "invalid bearer token"),
    ] {
        let error = StreamError::from(AnthropicError::Auth {
            status,
            error: api_error(error_type, message),
        });

        assert_eq!(error.kind, StreamErrorKind::AuthRejected, "{message}");
        assert!(error.is_auth_rejected(), "{message}");
        assert!(error.needs_credential_switch(), "{message}");
        assert!(!error.is_retryable(), "{message}");
        assert!(
            error.message().contains(message),
            "the provider's reason must survive: {}",
            error.message()
        );
    }
}

/// An API key request carries JP's system prompt alone, with the cache
/// breakpoint on its last block.
#[test]
fn test_system_prompt_carries_the_cache_breakpoint() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-5").try_into().unwrap(),
        display_name: Some("Claude Sonnet 5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let query = || ChatQuery {
        thread: Thread {
            system_prompt: Some("You are Jean-Pierre.".to_owned()),
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    let api_key = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));

    let api_key_body = api_key.request_value(&model, query()).unwrap();

    // The default short cache policy.
    assert_eq!(
        api_key_body["system"],
        serde_json::json!([{
            "type": "text",
            "text": "You are Jean-Pierre.",
            "cache_control": { "type": "ephemeral", "ttl": "5m" },
        }])
    );
}

/// Unit test: Verify Opus 4.6 generates adaptive thinking request.
#[test]
fn test_opus_4_6_request_uses_adaptive_thinking() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: Some("Claude Opus 4.6".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, ..) = create_request(&model, query, true, &beta).unwrap();
    assert!(!is_structured);

    // Verify adaptive thinking is used
    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );

    // Verify output_config has effort set (defaults to High)
    assert!(request.output_config.is_some());
    let output_config = request.output_config.unwrap();
    assert_eq!(output_config.effort, Some(Effort::High));
    assert_eq!(output_config.format, None);
}

/// Unit test: Verify `XHigh` effort maps to `Effort::XHigh` for Opus 4.7.
#[test]
fn test_opus_4_7_xhigh_effort_mapping() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-7").try_into().unwrap(),
        display_name: Some("Claude Opus 4.7".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(true, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::XHigh),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );
    let output_config = request.output_config.unwrap();
    assert_eq!(output_config.effort, Some(Effort::XHigh));
}

/// Unit test: Verify `XHigh` effort falls back to `High` for Opus 4.6 (no xhigh
/// support).
#[test]
fn test_opus_4_6_xhigh_falls_back_to_high() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: Some("Claude Opus 4.6".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::XHigh),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    let output_config = request.output_config.unwrap();
    assert_eq!(output_config.effort, Some(Effort::High));
}

/// Unit test: Verify Max effort maps to `Effort::Max` for Opus 4.6.
#[test]
fn test_opus_4_6_max_effort_mapping() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: Some("Claude Opus 4.6".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)), // supports max
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::Max),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    // Verify Max effort is used
    assert!(request.output_config.is_some());
    let output_config = request.output_config.unwrap();
    assert_eq!(output_config.effort, Some(Effort::Max));
}

/// An API payload carrying the capability shape Anthropic reports for an
/// adaptive-thinking model with a 1M context and 128k output ceiling.
fn adaptive_api_model(id: &str, display_name: &str, xhigh: bool, max: bool) -> types::Model {
    serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": id,
        "display_name": display_name,
        "created_at": "",
        "max_input_tokens": 1_000_000,
        "max_tokens": 128_000,
        "capabilities": {
            "context_management": {"supported": true},
            "structured_outputs": {"supported": true},
            "effort": {
                "supported": true,
                "low": {"supported": true},
                "medium": {"supported": true},
                "high": {"supported": true},
                "xhigh": {"supported": xhigh},
                "max": {"supported": max},
            },
            "thinking": {
                "supported": true,
                "types": {"adaptive": {"supported": true}, "enabled": {"supported": false}},
            },
        },
    }))
    .unwrap()
}

/// Verify the `map_model` arm for Claude Opus 4.8 produces the expected
/// `ModelDetails`.
/// This is the regression test that catches typos in the declarative model
/// table.
#[test]
fn test_map_model_opus_4_8() {
    let model = adaptive_api_model("claude-opus-4-8", "Claude Opus 4.8", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-opus-4-8").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Opus 4.8"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true))
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
}

/// Verify the `map_model` arm for Claude Opus 5.
///
/// Opus 5 is adaptive like Fable 5, but unlike Fable it still accepts
/// `thinking: disabled`, so the disabled-thinking and soft-force paths differ.
#[test]
fn test_map_model_opus_5() {
    let model = adaptive_api_model("claude-opus-5", "Claude Opus 5", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(details.id, (PROVIDER, "claude-opus-5").try_into().unwrap());
    assert_eq!(details.display_name.as_deref(), Some("Claude Opus 5"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 5, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true))
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
    // Unlike Fable 5, Opus 5 can disable thinking. Like Fable, no prefill.
    assert!(details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Verify the `map_model` arm for Claude Opus 5.5.
///
/// Opus 5.5 always thinks, so JP must not send `thinking: disabled` and must
/// not hard-force a `tool_choice`; both are rejected with a 400.
#[test]
fn test_map_model_opus_5_5() {
    let model = adaptive_api_model("claude-opus-5-5", "Claude Opus 5.5", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-opus-5-5").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Opus 5.5"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 6, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Opus 5.6 always thinks and preserves thinking across turns.
#[test]
fn test_map_model_opus_5_6() {
    let model = adaptive_api_model("claude-opus-5-6", "Claude Opus 5.6", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-opus-5-6").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Opus 5.6"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 10, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.features, vec![
        "interleaved-thinking",
        "context-editing",
        "adaptive-thinking",
        PRESERVED_THINKING,
    ]);
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

#[test]
fn model_override_ids_are_unique() {
    assert_eq!(MODEL_OVERRIDES.duplicate_id(), None);
}

/// A dated snapshot takes its model's overrides but keeps its own id.
#[test]
fn test_map_model_snapshot_alias_uses_the_model_overrides() {
    let model = adaptive_api_model("claude-opus-4-7-20260416", "Claude Opus 4.7", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-opus-4-7-20260416").try_into().unwrap()
    );
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 1, 1)
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.prefill, Some(false));
}

/// Verify the `map_model` arm for Claude Sonnet 5.5.
///
/// Sonnet 5.5 rejects `thinking: disabled` and forced `tool_choice`, so it is
/// marked always-on like Opus 5.5, and carries the flag that turns `reasoning =
/// off` into `thinking: between_tools`.
#[test]
fn test_map_model_sonnet_5_5() {
    let model = adaptive_api_model("claude-sonnet-5-5", "Claude Sonnet 5.5", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-sonnet-5-5").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Sonnet 5.5"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 6, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.features, vec![
        "interleaved-thinking",
        "context-editing",
        "adaptive-thinking",
        BETWEEN_TOOLS_THINKING,
        PRESERVED_THINKING,
    ]);
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Sonnet 5.6 always thinks and rejects `between_tools`.
#[test]
fn test_map_model_sonnet_5_6() {
    let model = adaptive_api_model("claude-sonnet-5-6", "Claude Sonnet 5.6", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-sonnet-5-6").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Sonnet 5.6"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 10, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.features, vec![
        "interleaved-thinking",
        "context-editing",
        "adaptive-thinking",
        PRESERVED_THINKING,
    ]);
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// A query against the adaptive model `id` with the given reasoning config and
/// tool choice, built from the model as `map_model` reports it.
fn adaptive_request(
    id: &str,
    reasoning: PartialReasoningConfig,
    tool_choice: ToolChoice,
) -> (types::CreateMessagesRequest, Option<ForcedToolFallback>) {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = map_model(adaptive_api_model(id, id, true, true)).unwrap();

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(reasoning);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![
            ToolDefinition {
                name: "my_tool".into(),
                docs: ToolDocs::default(),
                parameters: json!({ "type": "object", "properties": {} }),
            },
            ToolDefinition {
                name: "other_tool".into(),
                docs: ToolDocs::default(),
                parameters: json!({ "type": "object", "properties": {} }),
            },
        ],
        tool_choice,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();
    (request, fallback)
}

/// Sonnet 5.5 answers `thinking: disabled` with a 400.
/// With reasoning off it gets `between_tools` instead, with no effort (so the
/// API default `high` applies, the highest level `between_tools` accepts) and
/// no `display`, which `between_tools` also rejects.
#[test]
fn test_sonnet_5_5_reasoning_off_sends_between_tools() {
    let (request, fallback) = adaptive_request(
        "claude-sonnet-5-5",
        PartialReasoningConfig::Off,
        ToolChoice::Auto,
    );

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::BetweenTools)
    );
    assert_eq!(request.output_config, None);
    assert!(fallback.is_none());
}

/// A model that always thinks and has no `between_tools` setting cannot turn
/// thinking off, so with reasoning off the request omits `thinking` and asks
/// for the lowest effort instead of the API default.
#[test]
fn test_always_on_reasoning_off_sends_the_lowest_effort() {
    for id in [
        "claude-sonnet-5-6",
        "claude-opus-5-6",
        "claude-opus-5-5",
        "claude-fable-5-2",
    ] {
        let (request, fallback) =
            adaptive_request(id, PartialReasoningConfig::Off, ToolChoice::Auto);

        assert_eq!(request.thinking, None, "{id}");
        assert_eq!(
            request.output_config,
            Some(OutputConfig {
                effort: Some(Effort::Low),
                format: None,
            }),
            "{id}"
        );
        assert!(fallback.is_none(), "{id}");
    }
}

/// A model that can disable thinking gets `thinking: disabled` with reasoning
/// off, and no effort.
#[test]
fn test_disableable_reasoning_off_sends_no_effort() {
    let (request, _) = adaptive_request(
        "claude-opus-5",
        PartialReasoningConfig::Off,
        ToolChoice::Auto,
    );

    assert_eq!(request.thinking, Some(types::ExtendedThinking::Disabled));
    assert_eq!(request.output_config, None);
}

/// Sonnet 5.6 and Opus 5.6 reject `tool_choice` `any` and `tool`, so a forced
/// call soft-forces with escalating nudges instead of the hard retry.
#[test]
fn test_claude_5_6_forced_tool_soft_forces_with_reasoning_off() {
    for id in ["claude-sonnet-5-6", "claude-opus-5-6"] {
        let (request, fallback) = adaptive_request(
            id,
            PartialReasoningConfig::Off,
            ToolChoice::Function("my_tool".into()),
        );

        assert_matches!(
            request.tool_choice,
            Some(types::ToolChoice::Auto { .. }),
            "{id}"
        );
        let fallback = fallback.expect("Expected an escalating-nudge fallback");
        assert_matches!(
            fallback.strategy,
            ForceStrategy::EscalatingNudge {
                remaining: SOFT_FORCE_MAX_RETRIES
            },
            "{id}"
        );
    }
}

/// With reasoning on, Sonnet 5.5 takes adaptive thinking with a summarized
/// display, so the progress updates it writes between tool calls arrive with
/// their text rather than empty.
/// It has preserved thinking, so the request also asks the API to drop thinking
/// blocks that no longer match.
#[test]
fn test_sonnet_5_5_reasoning_on_uses_summarized_adaptive_thinking() {
    let (request, _) = adaptive_request(
        "claude-sonnet-5-5",
        PartialReasoningConfig::Custom(PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::Max),
            exclude: Some(false),
        }),
        ToolChoice::Auto,
    );

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: Some(types::ThinkingBlockBinding {
                prefix_mismatch_behavior: types::PrefixMismatchBehavior::DropBlock,
            }),
        })
    );
    assert_eq!(request.output_config.unwrap().effort, Some(Effort::Max));
}

/// Sonnet 5.5 rejects `tool_choice` `any` and `tool` whatever the thinking
/// setting, so a forced call soft-forces even with reasoning off, and the
/// fallback never takes the disable-thinking hard retry.
#[test]
fn test_sonnet_5_5_forced_tool_soft_forces_with_reasoning_off() {
    let (request, fallback) = adaptive_request(
        "claude-sonnet-5-5",
        PartialReasoningConfig::Off,
        ToolChoice::Function("my_tool".into()),
    );

    assert_matches!(request.tool_choice, Some(types::ToolChoice::Auto { .. }));
    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::BetweenTools)
    );

    let fallback = fallback.expect("Expected an escalating-nudge fallback");
    assert_matches!(fallback.strategy, ForceStrategy::EscalatingNudge {
        remaining: SOFT_FORCE_MAX_RETRIES
    });
    assert_matches!(
        fallback.tool_choice,
        types::ToolChoice::Tool { ref name, .. } if name == "my_tool"
    );
}

/// A request for `id`, as `map_model` reports it, with `temperature`, `top_p`,
/// and `top_k` all configured.
fn sampling_request(id: &str) -> types::CreateMessagesRequest {
    let model = map_model(adaptive_api_model(id, id, true, true)).unwrap();

    let mut events = ConversationStream::new_test().with_turn("test");
    events.add_config_delta(
        serde_json::from_value::<jp_config::PartialAppConfig>(json!({
            "assistant": {"model": {"parameters": {
                "temperature": 0.5,
                "top_p": 0.75,
                "top_k": 10,
            }}}
        }))
        .unwrap(),
    );

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    create_request(&model, query, true, &beta).unwrap().0
}

/// Claude 4.7 and later answer any non-default sampling parameter with a 400,
/// so configured values are dropped rather than sent.
#[test]
fn test_sampling_parameters_dropped_for_models_that_reject_them() {
    for id in [
        "claude-sonnet-5-6",
        "claude-opus-5-6",
        "claude-sonnet-5-5",
        "claude-opus-5-5",
        "claude-opus-4-7",
    ] {
        let request = sampling_request(id);

        assert_eq!(request.temperature, None, "{id}");
        assert_eq!(request.top_p, None, "{id}");
        assert_eq!(request.top_k, None, "{id}");
    }
}

/// A model this binary does not know is newer than it, and every model since
/// Claude 4.7 rejects sampling parameters.
#[test]
fn test_sampling_parameters_dropped_for_unknown_models() {
    let request = sampling_request("claude-unreleased-9");

    assert_eq!(request.temperature, None);
    assert_eq!(request.top_p, None);
    assert_eq!(request.top_k, None);
}

#[test]
fn test_sampling_parameters_sent_to_models_that_accept_them() {
    let request = sampling_request("claude-sonnet-4-6");

    assert_eq!(request.temperature, Some(0.5));
    assert_eq!(request.top_p, Some(0.75));
    assert_eq!(request.top_k, Some(10));
}

/// Verify the `map_model` arm for Claude Fable 5.2.
///
/// Fable 5.2 always thinks, so JP must not send `thinking: disabled` and must
/// not hard-force a `tool_choice`; both are rejected with a 400.
#[test]
fn test_map_model_fable_5_2() {
    let model = adaptive_api_model("claude-fable-5-2", "Claude Fable 5.2", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-fable-5-2").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Fable 5.2"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 6, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Verify the `map_model` arm for Claude Fable 5.1 produces the expected
/// `ModelDetails`, including the `thinking-always-on` capability that stops JP
/// from sending `thinking: disabled` and from hard-forcing a `tool_choice`,
/// both of which Fable 5.1 rejects with a 400.
#[test]
fn test_map_model_fable_5_1() {
    let model = adaptive_api_model("claude-fable-5-1", "Claude Fable 5.1", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(
        details.id,
        (PROVIDER, "claude-fable-5-1").try_into().unwrap()
    );
    assert_eq!(details.display_name.as_deref(), Some("Claude Fable 5.1"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 6, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Verify the `map_model` arm for Claude Fable 5 produces the expected
/// `ModelDetails`, including the `thinking-always-on` capability that stops JP
/// from sending `thinking: disabled` (which Fable rejects).
#[test]
fn test_map_model_fable_5() {
    let model = adaptive_api_model("claude-fable-5", "Claude Fable 5", true, true);

    let details = map_model(model).unwrap();

    assert_eq!(details.id, (PROVIDER, "claude-fable-5").try_into().unwrap());
    assert_eq!(details.display_name.as_deref(), Some("Claude Fable 5"));
    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(
        details.knowledge_cutoff,
        NaiveDate::from_ymd_opt(2026, 1, 1)
    );
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true).always_on())
    );
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert!(details.features.contains(&"adaptive-thinking"));
    assert!(details.features.contains(&"interleaved-thinking"));
    assert!(details.features.contains(&"context-editing"));
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// Unknown models fall back to the API-reported token limits.
#[test]
fn test_map_model_unknown_uses_api_token_limits() {
    let model = types::Model {
        id: "claude-future-99".to_string(),
        display_name: "Claude Future 99".to_string(),
        created_at: String::new(),
        model_type: "model".to_string(),
        max_input_tokens: 200_000,
        max_tokens: 64_000,
        capabilities: types::ModelCapabilities::default(),
    };

    let details = map_model(model).unwrap();
    assert_eq!(details.max_output_tokens, Some(64_000));
    assert_eq!(details.context_window, Some(200_000));
    // The payload reports no capabilities at all, so support stays unknown
    // rather than being read as "unsupported".
    // reports it unsupported.
    assert_eq!(details.structured_output, None);
    // Absent from the override table, so cutoff and deprecation are unknown.
    assert_eq!(details.knowledge_cutoff, None);
    assert_eq!(details.deprecated, None);
}

/// A `0` token limit from the API means "unspecified", so it stays unknown and
/// the request later falls back to its default rather than capping at zero.
#[test]
fn test_map_model_unknown_zero_tokens_is_unknown() {
    let model = types::Model {
        id: "claude-future-99".to_string(),
        display_name: "Claude Future 99".to_string(),
        created_at: String::new(),
        model_type: "model".to_string(),
        max_input_tokens: 0,
        max_tokens: 0,
        capabilities: types::ModelCapabilities::default(),
    };

    let details = map_model(model).unwrap();
    assert_eq!(details.max_output_tokens, None);
    assert_eq!(details.context_window, None);
}

/// An API payload for a model absent from the table, carrying the capability
/// shape Anthropic reports for an adaptive-thinking model.
fn unknown_adaptive_model() -> types::Model {
    serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": "claude-future-99",
        "display_name": "Claude Future 99",
        "created_at": "",
        "max_input_tokens": 1_000_000,
        "max_tokens": 128_000,
        "capabilities": {
            "effort": {
                "supported": true,
                "low": {"supported": true},
                "medium": {"supported": true},
                "high": {"supported": true},
                "xhigh": {"supported": true},
                "max": {"supported": true},
            },
            "thinking": {
                "supported": true,
                "types": {"adaptive": {"supported": true}, "enabled": {"supported": false}},
            },
        },
    }))
    .unwrap()
}

/// A model whose reasoning support is unknown must not be treated as able to
/// disable thinking.
/// Sending `thinking: disabled` to a model that rejects it is a hard 400, while
/// leaving thinking enabled only costs tokens.
#[test]
fn test_unknown_reasoning_cannot_disable_thinking() {
    let details = ModelDetails::empty((PROVIDER, "claude-bare-99").try_into().unwrap());

    assert_eq!(details.reasoning, None, "fixture must be unknown");
    assert!(!details.supports_disabling_thinking());
}

/// Unknown models derive adaptive reasoning, including the effort ladder, from
/// the reported capabilities.
#[test]
fn test_map_model_unknown_derives_adaptive_reasoning() {
    let details = map_model(unknown_adaptive_model()).unwrap();
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(true, true))
    );
}

/// A model reporting only manual thinking derives budgetted reasoning.
#[test]
fn test_map_model_unknown_derives_budgetted_reasoning() {
    let model: types::Model = serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": "claude-manual-99",
        "display_name": "Manual 99",
        "created_at": "",
        "max_input_tokens": 0,
        "max_tokens": 0,
        "capabilities": {
            "thinking": {"supported": true, "types": {"enabled": {"supported": true}}},
        },
    }))
    .unwrap();

    let details = map_model(model).unwrap();
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::budgetted(1_024, None))
    );
}

/// Capabilities that say nothing about thinking leave support unknown, rather
/// than a defaulted `false` being read as "unsupported".
#[test]
fn test_map_model_unknown_without_thinking_data_stays_unknown() {
    let model: types::Model = serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": "claude-bare-99",
        "display_name": "Bare 99",
        "created_at": "",
        "max_input_tokens": 0,
        "max_tokens": 0,
        "capabilities": {},
    }))
    .unwrap();

    let details = map_model(model).unwrap();
    assert_eq!(details.reasoning, None);
}

/// Thinking reported as unsupported is recorded as known-unsupported.
#[test]
fn test_map_model_unknown_thinking_unsupported() {
    let model: types::Model = serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": "claude-nothink-99",
        "display_name": "NoThink 99",
        "created_at": "",
        "max_input_tokens": 0,
        "max_tokens": 0,
        "capabilities": {
            "thinking": {"supported": false, "types": {"adaptive": {"supported": false}}},
        },
    }))
    .unwrap();

    let details = map_model(model).unwrap();
    assert_eq!(details.reasoning, Some(ReasoningDetails::unsupported()));
}

/// Regression for invisible reasoning: an unknown model with adaptive
/// capabilities must send an explicit thinking block requesting summarized
/// display.
/// Omitting the field lets Anthropic apply its own `display: "omitted"`
/// default, which bills thinking tokens that never reach the transcript.
#[test]
fn test_unknown_model_requests_summarized_thinking() {
    let details = map_model(unknown_adaptive_model()).unwrap();

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&details, query, true, &beta).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );
}

/// Capabilities are read per property: a response that reports thinking but
/// says nothing about structured output leaves the latter unknown, rather than
/// letting one reported capability imply the others are unsupported.
#[test]
fn test_map_model_unreported_capability_stays_unknown() {
    let model: types::Model = serde_json::from_value(serde_json::json!({
        "type": "model",
        "id": "claude-partial-99",
        "display_name": "Partial 99",
        "created_at": "",
        "max_input_tokens": 0,
        "max_tokens": 0,
        "capabilities": {
            "thinking": {
                "supported": true,
                "types": {"adaptive": {"supported": true}},
            },
        },
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    // Reported, so known.
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::adaptive(false, false))
    );
    assert!(details.features.contains(&"interleaved-thinking"));

    // Unreported, so unknown rather than false.
    assert_eq!(details.structured_output, None);
    assert!(!details.features.contains(&"context-editing"));
}

/// A model whose reasoning support the API never reported still gets an
/// explicit adaptive thinking block.
/// Sending no thinking field lets Anthropic's own default apply, which bills
/// reasoning tokens that never reach the transcript.
#[test]
fn test_unknown_reasoning_infers_adaptive_thinking() {
    let mut model = ModelDetails::empty((PROVIDER, "claude-future-99").try_into().unwrap());
    model.max_output_tokens = Some(128_000);
    assert_eq!(model.reasoning, None, "fixture must be unknown");

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::High),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );
    assert_eq!(request.output_config.unwrap().effort, Some(Effort::High));
}

/// Build a request carrying `tier`.
///
/// Spelled out rather than using the crate's `Result` alias, which `jp_test`
/// shadows in this file.
fn tier_request(
    tier: Option<ServiceTier>,
) -> std::result::Result<types::CreateMessagesRequest, Error> {
    let model = ModelDetails::empty((PROVIDER, "claude-opus-5").try_into().unwrap());

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.service_tier = tier;
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    create_request(&model, query, true, &BetaFeatures(vec![])).map(|(request, ..)| request)
}

/// The two fields Anthropic splits the concept across.
///
/// Returned together because the invariant worth pinning is that each tier sets
/// one of them and leaves the other alone: fast mode is unavailable under a
/// Priority Tier commitment, so a request naming both is one Anthropic rejects.
fn tier_fields(tier: Option<ServiceTier>) -> (Option<types::ServiceTier>, Option<types::Speed>) {
    let request = tier_request(tier).unwrap();
    (request.service_tier, request.speed)
}

#[test]
fn request_omits_both_tier_fields_when_unset() {
    assert_eq!(tier_fields(None), (None, None));
}

/// `off` sends neither field, which leaves Anthropic's own default in force:
/// `service_tier: "auto"` and standard speed.
#[test]
fn request_omits_both_tier_fields_for_off() {
    assert_eq!(tier_fields(Some(ServiceTier::Off)), (None, None));
}

#[test]
fn request_maps_standard_to_the_commitment_field() {
    assert_eq!(
        tier_fields(Some(ServiceTier::Standard)),
        (Some(types::ServiceTier::StandardOnly), None)
    );
}

/// `priority` carries the beta that admits `speed` along with the request, so
/// it needs nothing configured by the caller.
#[test]
fn request_maps_priority_to_fast_mode_and_carries_its_own_beta() {
    let request = tier_request(Some(ServiceTier::Priority)).unwrap();

    assert_eq!(request.speed, Some(types::Speed::Fast));
    assert_eq!(request.service_tier, None);
    assert_eq!(request.betas, vec![FAST_MODE_BETA.to_owned()]);
}

/// Only a fast-mode request asks for the beta.
///
/// It gates a research preview an account can lack access to, so requesting it
/// on traffic that does not need it risks refusals on that traffic.
#[test]
fn no_other_tier_asks_for_the_fast_mode_beta() {
    for tier in [None, Some(ServiceTier::Off), Some(ServiceTier::Standard)] {
        let request = tier_request(tier).unwrap();
        assert!(
            request.betas.is_empty(),
            "{tier:?} must not request a beta, got {:?}",
            request.betas
        );
    }
}

/// Anthropic sells no discounted latency-tolerant tier.
/// Substituting the neighbouring rung would quietly bill standard rates for a
/// request that asked to be cheap, so the turn is refused instead.
#[test]
fn request_refuses_flex() {
    let error = tier_request(Some(ServiceTier::Flex)).expect_err("flex has no Anthropic mapping");

    assert_matches!(error, Error::UnsupportedServiceTier {
        provider: ProviderId::Anthropic,
        tier: ServiceTier::Flex,
    });
    assert_eq!(
        error.to_string(),
        "The `anthropic` provider has no `flex` service tier"
    );
}

/// An explicit `off` on a model whose support is unknown sends `thinking:
/// disabled` rather than nothing.
///
/// Sending nothing takes a provider default that, on a modern model, thinks and
/// bills for reasoning the caller turned off.
/// A custom `base_url` may also serve a model that accepts the disable, so the
/// endpoint is the judge.
#[test]
fn test_off_on_unknown_model_attempts_disable() {
    let model = ModelDetails::empty((PROVIDER, "claude-future-99").try_into().unwrap());
    assert_eq!(model.reasoning, None, "fixture must be unknown");

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Disabled),
        "an explicit off must not be silently dropped"
    );
}

/// An effort the model does not support clamps to the nearest supported level
/// rather than being dropped or sent as-is.
#[test]
fn test_adaptive_effort_clamps_unsupported_levels() {
    let id = (PROVIDER, "claude-test").try_into().unwrap();

    // Fully supported ladder honours the request.
    assert_eq!(
        adaptive_effort(&id, ReasoningEffort::Max, None, true, true),
        Some(Effort::Max)
    );

    // No `max`, so it clamps to `xhigh`.
    assert_eq!(
        adaptive_effort(&id, ReasoningEffort::Max, None, true, false),
        Some(Effort::XHigh)
    );

    // Neither, so it clamps to `high`.
    assert_eq!(
        adaptive_effort(&id, ReasoningEffort::Max, None, false, false),
        Some(Effort::High)
    );
    assert_eq!(
        adaptive_effort(&id, ReasoningEffort::XHigh, None, false, false),
        Some(Effort::High)
    );

    // `auto` leaves the choice to the model.
    assert_eq!(
        adaptive_effort(&id, ReasoningEffort::Auto, None, true, true),
        None
    );
}

/// A `stop_reason: "refusal"` maps to `FinishReason::Refused`, carrying the
/// category and explanation from `stop_details`.
#[test]
fn test_map_message_delta_refusal() {
    let delta: types::MessageDelta = serde_json::from_value(serde_json::json!({
        "stop_reason": "refusal",
        "stop_details": {
            "type": "refusal",
            "category": "cyber",
            "explanation": "This request was declined.",
        },
    }))
    .unwrap();

    assert!(matches!(
        map_message_delta(&delta),
        Some(Event::Finished(FinishReason::Refused { category, explanation }))
            if category.as_deref() == Some("cyber")
                && explanation.as_deref() == Some("This request was declined.")
    ));
}

/// A response that could not match its structured output or strict tool schema
/// arrives with `stop_reason: "schema_enforcement_failed"` and no
/// `stop_details`.
/// It fails the request, so the `message_stop` that follows cannot report the
/// response as completed.
#[test]
fn test_map_event_schema_enforcement_failed_is_an_error() {
    let event: types::MessagesStreamEvent = serde_json::from_value(serde_json::json!({
        "type": "message_delta",
        "delta": {
            "stop_reason": "schema_enforcement_failed",
            "stop_details": null,
        },
    }))
    .unwrap();

    let mut mapped = map_event(event, true);
    let error = mapped.remove(0).unwrap_err();

    assert!(mapped.is_empty());
    assert_eq!(
        error.message(),
        "The model's response did not match the requested output schema or a strict tool schema"
    );
    assert_eq!(error.kind, StreamErrorKind::UnusableResponse {
        retryable: true
    });
}

/// A response that fills the context window is truncated, so it must not end in
/// `FinishReason::Completed` when the following `message_stop` arrives.
#[test]
fn test_map_message_delta_context_window_exceeded() {
    let delta: types::MessageDelta = serde_json::from_value(serde_json::json!({
        "stop_reason": "model_context_window_exceeded",
    }))
    .unwrap();

    assert_eq!(
        map_message_delta(&delta),
        Some(Event::Finished(FinishReason::Other(
            "model_context_window_exceeded".into()
        )))
    );
}

/// An uncategorized refusal (no `stop_details`) still maps to `Refused`, with
/// both fields `None`.
#[test]
fn test_map_message_delta_refusal_uncategorized() {
    let delta: types::MessageDelta =
        serde_json::from_value(serde_json::json!({ "stop_reason": "refusal" })).unwrap();

    assert!(matches!(
        map_message_delta(&delta),
        Some(Event::Finished(FinishReason::Refused {
            category: None,
            explanation: None,
        }))
    ));
}

/// A `fallback` block ends the response as a refusal from the requested model,
/// naming the suggested fallback model.
#[test]
fn test_map_content_start_fallback_is_a_refusal() {
    let block: types::MessageContent = serde_json::from_value(serde_json::json!({
        "type": "fallback",
        "from": {"model": "claude-fable-5-2"},
        "to": {"model": "claude-opus-4-8"},
        "trigger": {"type": "refusal", "category": "cyber"},
    }))
    .unwrap();

    assert_eq!(
        map_content_start(block, 0, false),
        Some(Event::Finished(FinishReason::Refused {
            category: Some("cyber".to_owned()),
            explanation: Some("the provider suggested claude-opus-4-8 instead".to_owned()),
        }))
    );
}

/// Fable 5 always runs with adaptive thinking.
/// Even when reasoning is disabled, the request must not send `thinking:
/// disabled`, which the API rejects with a 400 error.
#[test]
fn test_fable_5_reasoning_off_omits_disabled_thinking() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-fable-5").try_into().unwrap(),
        display_name: Some("Claude Fable 5".to_string()),
        context_window: Some(1_000_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(true, true).always_on()),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    // Thinking-always-on model: the disabled-thinking branch is skipped, so no
    // `thinking` field is sent and the model thinks adaptively.
    assert_eq!(request.thinking, None);
}

/// Unit test: Verify budget-based model (Opus 4.5) still uses Enabled thinking.
#[test]
fn test_opus_4_5_uses_budgetted_thinking() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-5").try_into().unwrap(),
        display_name: Some("Claude Opus 4.5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["interleaved-thinking"],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    // Verify budget-based thinking is used (not adaptive)
    assert!(matches!(
        request.thinking,
        Some(types::ExtendedThinking::Enabled { .. })
    ));

    // Verify output_config is NOT set for budget-based models
    assert!(request.output_config.is_none());
}

/// Verify structured output sets `output_config.format` when the last event is
/// a `ChatRequest` with a schema.
#[test]
fn test_structured_output_sets_format() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: Some("Claude Sonnet 4.5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"name": {"type": "string"}})),
    ]);

    let events = ConversationStream::new_test().with_turn(ChatRequest {
        content: "Extract contacts".into(),
        schema: Some(schema),
        resources: vec![],
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, ..) = create_request(&model, query, true, &beta).unwrap();

    assert!(is_structured);
    assert!(request.output_config.is_some());
    let output_config = request.output_config.unwrap();
    // No adaptive thinking, so effort should be None.
    assert_eq!(output_config.effort, None);
    // transform_schema adds additionalProperties: false for objects.
    let expected_schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"name": {"type": "string"}})),
        ("additionalProperties".into(), json!(false)),
    ]);
    assert_eq!(
        output_config.format,
        Some(JsonOutputFormat::JsonSchema {
            schema: expected_schema
        })
    );
}

/// When the last event is NOT a `ChatRequest` (e.g. a `ChatResponse`), no
/// structured output should be configured even if a prior `ChatRequest` had a
/// schema.
#[test]
fn test_schema_ignored_when_last_event_is_not_chat_request() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: None,
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();

    // First turn: structured request
    events.start_turn(ChatRequest {
        content: "Extract contacts".into(),
        schema: Some(Map::from_iter([("type".into(), json!("object"))])),
        resources: vec![],
        author: None,
    });

    // Then a response (now the last event is not a ChatRequest)
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::structured(json!({"name": "Alice"})))
        .build()
        .unwrap();

    // Follow-up without schema
    events.start_turn(ChatRequest {
        content: "Explain what you found".into(),
        schema: None,
        resources: vec![],
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (_, is_structured, ..) = create_request(&model, query, true, &beta).unwrap();
    assert!(!is_structured);
}

/// Adaptive thinking + structured output should coexist on `OutputConfig`.
#[test]
fn test_adaptive_thinking_with_structured_output() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: Some("Claude Opus 4.6".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    // A fixed shape: a bare `{"type": "object"}` is free-form, which
    // Anthropic cannot constrain.
    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"name": {"type": "string"}})),
    ]);

    let events = ConversationStream::new_test().with_turn(ChatRequest {
        content: "Extract data".into(),
        schema: Some(schema),
        resources: vec![],
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, ..) = create_request(&model, query, true, &beta).unwrap();

    assert!(is_structured);
    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
            block_binding: None,
        })
    );

    let output_config = request.output_config.unwrap();
    // Both effort and format should be present.
    assert_eq!(output_config.effort, Some(Effort::High));
    let expected_schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"name": {"type": "string"}})),
        ("additionalProperties".into(), json!(false)),
    ]);
    assert_eq!(
        output_config.format,
        Some(JsonOutputFormat::JsonSchema {
            schema: expected_schema
        })
    );
}

/// When reasoning is enabled and `tool_choice` is forced, `create_request`
/// should downgrade to auto + system prompt nudge, and return a
/// `ForcedToolFallback` so `call()` can retry with forced `tool_choice` and
/// thinking disabled.
#[test]
fn test_forced_tool_with_reasoning_returns_fallback() {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: Some("Claude Sonnet 4.5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![ToolDefinition {
            name: "my_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({ "type": "object", "properties": {} }),
        }],
        tool_choice: ToolChoice::Function("my_tool".into()),
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    // tool_choice should have been downgraded to auto.
    assert!(
        matches!(request.tool_choice, Some(types::ToolChoice::Auto { .. })),
        "Expected Auto tool_choice, got {:?}",
        request.tool_choice
    );

    // Single tool + Function gets normalized to Required (→ Any).
    let fallback = fallback.expect("Expected ForcedToolFallback to be Some");
    assert!(
        matches!(fallback.tool_choice, types::ToolChoice::Any { .. }),
        "Expected Any (Required) tool_choice in fallback, got {:?}",
        fallback.tool_choice
    );

    // System prompt should contain the nudge.
    let system = request.system.as_ref().expect("Expected system prompt");
    let system_text = match system {
        types::System::Content(parts) => parts
            .iter()
            .map(|p| match p {
                types::SystemContent::Text(t) => t.text.as_str(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        types::System::String(s) => s.clone(),
    };
    assert!(
        system_text.contains("MUST"),
        "System prompt should contain tool forcing nudge"
    );
}

/// Fable 5 keeps thinking on permanently, so the disable-thinking hard retry
/// isn't available.
/// `create_request` downgrades to a soft-force (auto + system nudge) and sets
/// up an escalating-nudge fallback that keeps thinking on.
#[test]
fn test_forced_tool_thinking_always_on_uses_escalating_nudge() {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = ModelDetails {
        id: (PROVIDER, "claude-fable-5").try_into().unwrap(),
        display_name: Some("Claude Fable 5".to_string()),
        context_window: Some(1_000_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(true, true).always_on()),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![ToolDefinition {
            name: "my_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({ "type": "object", "properties": {} }),
        }],
        tool_choice: ToolChoice::Function("my_tool".into()),
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    // Thinking-always-on model uses the escalating-nudge strategy, not the
    // disable-thinking hard retry.
    let fallback = fallback.expect("Expected an escalating-nudge fallback");
    assert!(matches!(
        fallback.strategy,
        ForceStrategy::EscalatingNudge {
            remaining: SOFT_FORCE_MAX_RETRIES
        }
    ));

    // The soft-force downgrade still happens: tool_choice becomes auto and the
    // system prompt carries the nudge.
    assert!(
        matches!(request.tool_choice, Some(types::ToolChoice::Auto { .. })),
        "Expected Auto tool_choice, got {:?}",
        request.tool_choice
    );
    let system = request.system.as_ref().expect("Expected system prompt");
    let system_text = match system {
        types::System::Content(parts) => parts
            .iter()
            .map(|p| match p {
                types::SystemContent::Text(t) => t.text.as_str(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        types::System::String(s) => s.clone(),
    };
    assert!(
        system_text.contains("MUST"),
        "System prompt should contain tool forcing nudge"
    );

    // Thinking stays adaptive, never disabled.
    assert!(matches!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive { .. })
    ));
}

/// Fable 5 keeps thinking on even when the user sets `reasoning = "off"` (it
/// cannot disable thinking), so a real forced `tool_choice` would still 400.
/// The gate must treat thinking-always-on as active and soft-force regardless
/// of the reasoning config.
#[test]
fn test_forced_tool_thinking_always_on_reasoning_off_still_soft_forces() {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = ModelDetails {
        id: (PROVIDER, "claude-fable-5").try_into().unwrap(),
        display_name: Some("Claude Fable 5".to_string()),
        context_window: Some(1_000_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(true, true).always_on()),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![ToolDefinition {
            name: "my_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({ "type": "object", "properties": {} }),
        }],
        tool_choice: ToolChoice::Function("my_tool".into()),
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    // The forced choice must be downgraded to auto; sending it while thinking is
    // active is the 400 this guards against.
    assert!(
        matches!(request.tool_choice, Some(types::ToolChoice::Auto { .. })),
        "Expected Auto tool_choice, got {:?}",
        request.tool_choice
    );

    // The escalating-nudge fallback is set up (thinking stays on, can't disable).
    let fallback = fallback.expect("Expected an escalating-nudge fallback");
    assert!(matches!(
        fallback.strategy,
        ForceStrategy::EscalatingNudge { .. }
    ));

    // Thinking is never disabled for Fable; with reasoning off the field is
    // omitted and the model thinks adaptively.
    assert_eq!(request.thinking, None);
}

/// With multiple tools, `Function("specific")` is NOT normalized to `Required`
/// and the fallback should carry `Tool { name }` so the retry targets that
/// specific tool.
#[test]
fn test_forced_tool_function_multi_tool_preserves_name() {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: Some("Claude Sonnet 4.5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![
            ToolDefinition {
                name: "read_file".into(),
                docs: ToolDocs::default(),
                parameters: json!({ "type": "object", "properties": {} }),
            },
            ToolDefinition {
                name: "commit".into(),
                docs: ToolDocs::default(),
                parameters: json!({ "type": "object", "properties": {} }),
            },
        ],
        tool_choice: ToolChoice::Function("commit".into()),
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    assert!(
        matches!(request.tool_choice, Some(types::ToolChoice::Auto { .. })),
        "Expected Auto tool_choice, got {:?}",
        request.tool_choice
    );

    let fallback = fallback.expect("Expected ForcedToolFallback to be Some");
    assert!(
        matches!(fallback.tool_choice, types::ToolChoice::Tool { ref name, .. } if name == "commit"),
        "Expected Tool {{ name: \"commit\" }} in fallback, got {:?}",
        fallback.tool_choice
    );

    // is_satisfied_by should only accept the specific tool.
    assert!(!fallback.is_satisfied_by(&[]));
    assert!(!fallback.is_satisfied_by(&["read_file".into()]));
    assert!(fallback.is_satisfied_by(&["commit".into()]));
    assert!(fallback.is_satisfied_by(&["read_file".into(), "commit".into()]));
}

/// `is_satisfied_by` for `Any` (Required) accepts any tool call.
#[test]
fn test_fallback_any_satisfied_by_any_tool() {
    let fb = ForcedToolFallback {
        tool_choice: types::ToolChoice::any(),
        strategy: ForceStrategy::DisableThinking,
    };
    assert!(!fb.is_satisfied_by(&[]));
    assert!(fb.is_satisfied_by(&["whatever".into()]));
}

/// Without reasoning, forced `tool_choice` should NOT produce a fallback.
#[test]
fn test_forced_tool_without_reasoning_no_fallback() {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = ModelDetails {
        id: (PROVIDER, "claude-3-haiku-20240307").try_into().unwrap(),
        display_name: Some("Claude 3 Haiku".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(4_096),
        reasoning: Some(ReasoningDetails::unsupported()),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![ToolDefinition {
            name: "my_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({ "type": "object", "properties": {} }),
        }],
        tool_choice: ToolChoice::Required,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    // No fallback needed - tool_choice should stay as forced (any).
    assert!(fallback.is_none(), "Expected no fallback without reasoning");
    assert!(
        matches!(request.tool_choice, Some(types::ToolChoice::Any { .. })),
        "Expected Any tool_choice, got {:?}",
        request.tool_choice
    );
}

/// With reasoning + auto `tool_choice`, no fallback should be produced.
#[test]
fn test_auto_tool_choice_with_reasoning_no_fallback() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: Some("Claude Sonnet 4.5".to_string()),
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (_, _, fallback, _) = create_request(&model, query, true, &beta).unwrap();

    assert!(
        fallback.is_none(),
        "Expected no fallback with auto tool_choice"
    );
}

#[test]
fn test_find_merge_point_edge_cases() {
    struct TestCase {
        left: &'static str,
        right: &'static str,
        expected: &'static str,
        max_search: usize,
    }

    let cases = IndexMap::from([
        ("no overlap", TestCase {
            left: "Hello",
            right: " world",
            expected: "Hello world",
            max_search: 500,
        }),
        ("single word overlap", TestCase {
            left: "The quick brown",
            right: "brown fox",
            expected: "The quick brown fox",
            max_search: 500,
        }),
        ("minimal overlap (5 chars)", TestCase {
            expected: "abcdefghij",
            left: "abcdefgh",
            right: "defghij",
            max_search: 500,
        }),
        (
            "below minimum overlap (4 chars) - should not merge",
            TestCase {
                left: "abcd",
                right: "abcd",
                expected: "abcdabcd",
                max_search: 500,
            },
        ),
        ("complete overlap", TestCase {
            left: "Hello world",
            right: "world",
            expected: "Hello world",
            max_search: 500,
        }),
        ("overlap with punctuation", TestCase {
            left: "Hello, how are",
            right: "how are you?",
            expected: "Hello, how are you?",
            max_search: 500,
        }),
        ("overlap with whitespace", TestCase {
            left: "Hello     ",
            right: "     world",
            expected: "Hello     world",
            max_search: 500,
        }),
        ("unicode overlap", TestCase {
            left: "Hello 世界",
            right: "世界 friend",
            expected: "Hello 世界 friend",
            max_search: 500,
        }),
        ("long overlap", TestCase {
            left: "The quick brown fox jumps",
            right: "fox jumps over the lazy dog",
            expected: "The quick brown fox jumpsfox jumps over the lazy dog",
            max_search: 8,
        }),
        ("empty right", TestCase {
            left: "Hello",
            right: "",
            expected: "Hello",
            max_search: 500,
        }),
    ]);

    let min_overlap = 5;
    for (
        name,
        TestCase {
            left,
            right,
            expected,
            max_search,
        },
    ) in cases
    {
        let pos = find_merge_point(left, right, max_search, min_overlap);
        let result = format!("{left}{}", &right[pos..]);
        assert_eq!(result, expected, "Failed test case: {name}");
    }
}

/// When the last event is an assistant message and the model does not support
/// prefill, a synthetic user "continue" message is appended.
#[test]
fn test_continue_injected_when_prefill_unsupported() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        // Prefill unsupported.
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn(ChatRequest {
        content: "Tell me about X".into(),
        schema: None,
        resources: vec![],
        author: None,
    });
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("X is a topic that was first"))
        .build()
        .unwrap();

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    // Last message should be the synthetic continue message.
    let last = request.messages.last().unwrap();
    assert_eq!(last.role, types::MessageRole::User);
    assert_eq!(request.messages.len(), 3); // user, assistant, synthetic user
}

/// When the model supports prefill, no synthetic message is injected even if
/// the last event is an assistant message.
#[test]
fn test_prefill_preserved_for_supported_models() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: Some(true),
        subscription: None,
        features: vec!["interleaved-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn(ChatRequest {
        content: "Tell me about X".into(),
        schema: None,
        resources: vec![],
        author: None,
    });
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("X is a topic that was first"))
        .build()
        .unwrap();

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    // Last message should be the assistant message (prefill), not a synthetic user message.
    let last = request.messages.last().unwrap();
    assert_eq!(last.role, types::MessageRole::Assistant);
    assert_eq!(request.messages.len(), 2); // user, assistant
}

/// Normal flow: last event is a user message.
/// No injection needed regardless of prefill support.
#[test]
fn test_no_injection_when_last_message_is_user() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let events = ConversationStream::new_test().with_turn("What is 2+2?");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    let last = request.messages.last().unwrap();
    assert_eq!(last.role, types::MessageRole::User);
    assert_eq!(request.messages.len(), 1); // just the user message
}

#[test]
fn test_create_request_resends_signed_thinking_as_native_block() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: Some(true),
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("First question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("internal reasoning"))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_123"),
        ConversationEvent::now(ChatResponse::message("Visible answer")),
    ]);
    events.start_turn("Follow-up question");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(request.messages.len(), 3);
    let assistant = &request.messages[1];
    assert_eq!(assistant.role, types::MessageRole::Assistant);
    assert_eq!(assistant.content.0.len(), 2);

    assert!(matches!(
        &assistant.content.0[0],
        types::MessageContent::Thinking(types::Thinking {
            thinking,
            signature,
        }) if thinking == "internal reasoning" && signature.as_deref() == Some("sig_123")
    ));
    assert!(matches!(
        &assistant.content.0[1],
        types::MessageContent::Text(text) if text.text == "Visible answer"
    ));
}

#[test]
fn test_create_request_resends_redacted_thinking_as_native_block() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: Some(true),
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("First question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning(""))
            .with_metadata_field(REDACTED_THINKING_KEY, "encrypted_payload"),
        ConversationEvent::now(ChatResponse::message("Visible answer")),
    ]);
    events.start_turn("Follow-up question");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(request.messages.len(), 3);
    let assistant = &request.messages[1];
    assert_eq!(assistant.role, types::MessageRole::Assistant);
    assert_eq!(assistant.content.0.len(), 2);

    assert!(matches!(
        &assistant.content.0[0],
        types::MessageContent::RedactedThinking { data } if data == "encrypted_payload"
    ));
    assert!(matches!(
        &assistant.content.0[1],
        types::MessageContent::Text(text) if text.text == "Visible answer"
    ));
}

/// Reasoning without an Anthropic signature is omitted rather than sent as
/// text: Anthropic refuses requests that carry reasoning in message content
/// (`reasoning_extraction`).
#[test]
fn test_create_request_drops_reasoning_without_signature() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: Some(true),
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("First question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("internal reasoning")),
        ConversationEvent::now(ChatResponse::message("Visible answer")),
    ]);
    events.start_turn("Follow-up question");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        serde_json::json!([
            {"role":"user","content":[{"type":"text","text":"First question"}]},
            {"role":"assistant","content":[{"type":"text","text":"Visible answer"}]},
            {"role":"user","content":[{"type":"text","text":"Follow-up question"}]}
        ])
    );
}

/// A textless thinking block whose signature was stripped by a repair patch
/// leaves an empty unsigned reasoning event, which is omitted from the request.
#[test]
fn test_create_request_drops_empty_reasoning() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: Some(true),
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("First question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("")),
        ConversationEvent::now(ChatResponse::message("Visible answer")),
    ]);
    events.start_turn("Follow-up question");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    let assistant = &request.messages[1];
    assert_eq!(assistant.role, types::MessageRole::Assistant);
    assert_eq!(
        assistant.content.0.len(),
        1,
        "the empty reasoning event contributes no content block"
    );
    assert!(matches!(
        &assistant.content.0[0],
        types::MessageContent::Text(text) if text.text == "Visible answer"
    ));
}

/// When the conversation ends with an assistant turn carrying signed thinking
/// (a resumed or continued turn), Anthropic rejects that thinking as a native
/// block and refuses it as text, so it is dropped.
#[test]
fn test_create_request_drops_trailing_assistant_thinking() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        // Prefill is unsupported, so a synthetic continue message is appended
        // after the assistant turn.
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("internal reasoning"))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_123"),
        ConversationEvent::now(ChatResponse::message("partial answer")),
    ]);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        serde_json::json!([
            {"role":"user","content":[{"type":"text","text":"Question"}]},
            {"role":"assistant","content":[{"type":"text","text":"partial answer"}]},
            {"role":"user","content":[{"type":"text","text":CONTINUE_MESSAGE}]}
        ])
    );
}

/// A continued turn that produced only thinking leaves an empty assistant
/// message once that thinking is dropped.
/// The empty message is removed, so the request ends with the user's prompt and
/// needs no synthetic continue.
#[test]
fn test_create_request_removes_trailing_assistant_left_empty() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("internal reasoning"))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_123"),
    ]);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        serde_json::json!([
            {"role":"user","content":[{"type":"text","text":"Question"}]}
        ])
    );
}

/// When the user interrupts the assistant mid-reasoning and replies, the
/// unsigned partial reasoning is omitted and the reply is prefixed with
/// [`INTERRUPTED_REASONING_NOTE`] once, regardless of how many reasoning events
/// were omitted.
#[test]
fn test_create_request_notes_reasoning_interrupted_by_user() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("first partial thought")),
        ConversationEvent::now(ChatResponse::reasoning("second partial thought")),
        ConversationEvent::now(ChatRequest::from("No, the answer is Y.")),
    ]);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        serde_json::json!([
            {"role":"user","content":[
                {"type":"text","text":"Question"},
                {"type":"text","text":"Your previous turn was interrupted while you were still reasoning, before you replied.\n\nNo, the answer is Y."}
            ]}
        ])
    );
}

/// Reasoning from another provider is omitted like any other unsigned
/// reasoning; the assistant text that followed it is kept, and no interruption
/// note is added because the assistant replied.
#[test]
fn test_create_request_drops_reasoning_from_other_providers() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-opus-4-6").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(128_000),
        reasoning: Some(ReasoningDetails::adaptive(false, true)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["adaptive-thinking"],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.add_config_delta(
        serde_json::from_value::<jp_config::PartialAppConfig>(
            serde_json::json!({"assistant":{"model":{"id":"openai/gpt-6-astra"}}}),
        )
        .unwrap(),
    );
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("Foreign reasoning.")),
        ConversationEvent::now(ChatResponse::message("Foreign answer.")),
    ]);
    events.start_turn("Follow-up");

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        serde_json::json!([
            {"role":"user","content":[{"type":"text","text":"Question"}]},
            {"role":"assistant","content":[{"type":"text","text":"Foreign answer."}]},
            {"role":"user","content":[{"type":"text","text":"Follow-up"}]}
        ])
    );
}

/// Redacted thinking in the trailing assistant message is dropped alongside
/// signed thinking when continuing a turn.
#[test]
fn test_create_request_drops_trailing_redacted_thinking() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        // Prefill keeps the assistant message as the trailing continuation
        // target (no synthetic continue).
        prefill: Some(true),
        subscription: None,
        features: vec![],
    };

    let mut events = ConversationStream::new_test();
    events.start_turn("Question");
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning(""))
            .with_metadata_field(REDACTED_THINKING_KEY, "encrypted_payload"),
        ConversationEvent::now(ChatResponse::message("partial answer")),
    ]);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, ..) = create_request(&model, query, true, &beta).unwrap();

    let assistant = request.messages.last().unwrap();
    assert_eq!(assistant.role, types::MessageRole::Assistant);
    assert_eq!(assistant.content.0.len(), 1, "redacted thinking is dropped");
    assert!(matches!(
        &assistant.content.0[0],
        types::MessageContent::Text(text) if text.text == "partial answer"
    ));
}

mod strict_tools {
    use jp_tool::{ToolDefinition, ToolDocs};
    use serde_json::{Value, json};

    use super::convert_tools;

    /// One tool converted with strict tool use available, as it goes on the
    /// wire.
    fn converted(parameters: Value) -> Value {
        let tools = convert_tools(
            vec![ToolDefinition {
                name: "post".to_owned(),
                docs: ToolDocs::default(),
                parameters,
            }],
            true,
            None,
            &mut 0,
        );

        serde_json::to_value(tools.first().expect("one tool")).expect("serializable tool")
    }

    /// Strict tool use requires `additionalProperties: false` on every object,
    /// which would leave the model only `{}` for `body`.
    #[test]
    fn a_free_form_object_parameter_is_sent_unstrict() {
        let parameters = json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" },
                "body": { "type": "object" }
            },
            "required": ["url", "body"]
        });

        let tool = converted(parameters.clone());

        assert_eq!(tool.get("strict"), None);
        assert_eq!(tool["input_schema"], parameters);
    }

    /// Strict mode would overwrite `additionalProperties` and drop the extra
    /// keys a map type admits.
    #[test]
    fn a_map_type_parameter_is_sent_unstrict() {
        let parameters = json!({
            "type": "object",
            "properties": {
                "headers": {
                    "type": "object",
                    "properties": { "host": { "type": "string" } },
                    "additionalProperties": { "type": "string" }
                }
            }
        });

        let tool = converted(parameters.clone());

        assert_eq!(tool.get("strict"), None);
        assert_eq!(tool["input_schema"], parameters);
    }

    /// Strict mode would overwrite the root's `additionalProperties` and drop
    /// the dynamic keys the tool accepts.
    #[test]
    fn a_map_type_root_is_sent_unstrict() {
        let parameters = json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "additionalProperties": { "type": "string" }
        });

        let tool = converted(parameters.clone());

        assert_eq!(tool.get("strict"), None);
        assert_eq!(tool["input_schema"], parameters);
    }

    #[test]
    fn a_fixed_shape_stays_strict() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "url": { "type": "string" } },
            "required": ["url"]
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["input_schema"],
            json!({
                "type": "object",
                "properties": { "url": { "type": "string" } },
                "required": ["url"],
                "additionalProperties": false
            })
        );
    }
}

/// The free-form object sits in the root's `allOf` branch rather than its own
/// properties, which the check has to reach too.
#[test]
fn structured_output_with_a_free_form_object_in_a_root_all_of_is_refused() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: None,
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"id": {"type": "string"}})),
        (
            "allOf".into(),
            json!([{"type": "object", "properties": {"body": {"type": "object"}}}]),
        ),
    ]);
    let events = ConversationStream::new_test().with_turn(ChatRequest {
        content: "Extract".into(),
        schema: Some(schema),
        resources: vec![],
        author: None,
    });
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let error = create_request(&model, query, true, &BetaFeatures(vec![]))
        .expect_err("an open object cannot be constrained");

    assert_matches!(error, Error::UnsupportedOutputSchema { .. });
}

/// Anthropic always constrains structured output, and every object in the
/// grammar must be closed.
/// A free-form object could only ever come back as `{}`, so the request is
/// refused rather than answered with that.
#[test]
fn structured_output_with_a_free_form_object_is_refused() {
    let model = ModelDetails {
        id: (PROVIDER, "claude-sonnet-4-5").try_into().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: None,
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec![],
    };

    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), json!({"meta": {"type": "object"}})),
    ]);
    let events = ConversationStream::new_test().with_turn(ChatRequest {
        content: "Extract".into(),
        schema: Some(schema),
        resources: vec![],
        author: None,
    });
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let error = create_request(&model, query, true, &BetaFeatures(vec![]))
        .expect_err("an open object cannot be constrained");

    assert_eq!(
        error.to_string(),
        "The `anthropic` provider cannot constrain structured output to this schema: it contains \
         an object with no declared properties, or one that allows additional properties"
    );
}

mod transform_schema {
    use serde_json::{Map, Value, json};

    use super::transform_schema;

    #[expect(clippy::needless_pass_by_value)]
    fn schema(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn object_forces_additional_properties_false() {
        let input = schema(json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        }));

        let out = transform_schema(input);

        assert_eq!(out["additionalProperties"], json!(false));
        assert_eq!(out["required"], json!(["name"]));
        assert_eq!(out["properties"]["name"]["type"], "string");
    }

    #[test]
    fn object_drops_existing_additional_properties() {
        let input = schema(json!({
            "type": "object",
            "properties": {},
            "additionalProperties": true
        }));

        let out = transform_schema(input);
        assert_eq!(out["additionalProperties"], json!(false));
    }

    #[test]
    fn array_keeps_min_items_0_and_1() {
        for n in [0, 1] {
            let input = schema(json!({
                "type": "array",
                "items": { "type": "string" },
                "minItems": n
            }));

            let out = transform_schema(input);
            assert_eq!(out["minItems"], json!(n), "minItems {n} should be kept");
        }
    }

    #[test]
    fn array_moves_large_min_items_to_description() {
        let input = schema(json!({
            "type": "array",
            "items": { "type": "string" },
            "minItems": 3
        }));

        let out = transform_schema(input);
        assert!(out.get("minItems").is_none());
        let desc = out["description"].as_str().unwrap();
        assert!(
            desc.contains("minItems"),
            "description should mention minItems: {desc}"
        );
    }

    #[test]
    fn array_moves_max_items_to_description() {
        let input = schema(json!({
            "type": "array",
            "items": { "type": "string" },
            "maxItems": 5
        }));

        let out = transform_schema(input);
        assert!(out.get("maxItems").is_none());
        let desc = out["description"].as_str().unwrap();
        assert!(
            desc.contains("maxItems"),
            "description should mention maxItems: {desc}"
        );
    }

    #[test]
    fn string_keeps_supported_format() {
        let input = schema(json!({
            "type": "string",
            "format": "date-time"
        }));

        let out = transform_schema(input);
        assert_eq!(out["format"], "date-time");
        assert!(out.get("description").is_none());
    }

    #[test]
    fn string_moves_unsupported_format_to_description() {
        let input = schema(json!({
            "type": "string",
            "format": "phone-number"
        }));

        let out = transform_schema(input);
        assert!(out.get("format").is_none());
        let desc = out["description"].as_str().unwrap();
        assert!(
            desc.contains("phone-number"),
            "description should contain the format: {desc}"
        );
    }

    #[test]
    fn numeric_constraints_moved_to_description() {
        let input = schema(json!({
            "type": "integer",
            "minimum": 1,
            "maximum": 10,
            "description": "A number"
        }));

        let out = transform_schema(input);
        assert!(out.get("minimum").is_none());
        assert!(out.get("maximum").is_none());
        let desc = out["description"].as_str().unwrap();
        assert!(
            desc.starts_with("A number"),
            "should preserve original description"
        );
        assert!(desc.contains("minimum"), "should contain minimum: {desc}");
        assert!(desc.contains("maximum"), "should contain maximum: {desc}");
    }

    #[test]
    fn ref_passes_through() {
        let input = schema(json!({
            "$ref": "#/$defs/Address"
        }));

        let out = transform_schema(input);
        assert_eq!(out["$ref"], "#/$defs/Address");
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn root_ref_keeps_transformed_defs() {
        let input = schema(json!({
            "$ref": "#/$defs/Address",
            "$defs": {
                "Address": {
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "additionalProperties": true
                }
            }
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "$ref": "#/$defs/Address",
                "$defs": {
                    "Address": {
                        "type": "object",
                        "properties": { "city": { "type": "string" } },
                        "additionalProperties": false
                    }
                }
            })
        );
    }

    #[test]
    fn root_ref_keeps_transformed_definitions() {
        let input = schema(json!({
            "$ref": "#/definitions/Address",
            "definitions": {
                "Address": {
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "additionalProperties": true
                }
            }
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "$ref": "#/definitions/Address",
                "definitions": {
                    "Address": {
                        "type": "object",
                        "properties": { "city": { "type": "string" } },
                        "additionalProperties": false
                    }
                }
            })
        );
    }

    #[test]
    fn enum_list_is_kept() {
        let input = schema(json!({
            "type": "string",
            "enum": ["low", "medium", "high"],
            "description": "Priority"
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "type": "string",
                "enum": ["low", "medium", "high"],
                "description": "Priority"
            })
        );
    }

    #[test]
    fn enum_list_is_kept_in_nested_property() {
        let input = schema(json!({
            "type": "object",
            "properties": {
                "level": { "type": "integer", "enum": [1, 2, 3] }
            },
            "required": ["level"]
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "type": "object",
                "properties": {
                    "level": { "type": "integer", "enum": [1, 2, 3] }
                },
                "required": ["level"],
                "additionalProperties": false
            })
        );
    }

    #[test]
    fn array_member_enum_moves_to_description() {
        let input = schema(json!({
            "type": "array",
            "items": { "type": "string" },
            "enum": [["one"], ["two", "three"]]
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "{enum: [[\"one\"],[\"two\",\"three\"]]}"
            })
        );
    }

    #[test]
    fn mixed_enum_moves_whole_list_to_description() {
        let input = schema(json!({
            "enum": [1, "two", null, ["three"], { "four": 4 }]
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "description": "{enum: [1,\"two\",null,[\"three\"],{\"four\":4}]}"
            })
        );
    }

    #[test]
    fn non_list_enum_moves_to_description() {
        let input = schema(json!({
            "type": "string",
            "enum": "low"
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "type": "string",
                "description": "{enum: \"low\"}"
            })
        );
    }

    #[test]
    fn defs_recursively_transformed() {
        let input = schema(json!({
            "type": "object",
            "properties": {
                "addr": { "$ref": "#/$defs/Address" }
            },
            "$defs": {
                "Address": {
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "additionalProperties": true
                }
            }
        }));

        let out = transform_schema(input);
        let addr_def = out["$defs"]["Address"].as_object().unwrap();
        assert_eq!(addr_def["additionalProperties"], json!(false));
    }

    #[test]
    fn one_of_converted_to_any_of() {
        let input = schema(json!({
            "oneOf": [
                { "type": "string" },
                { "type": "integer" }
            ]
        }));

        let out = transform_schema(input);
        assert!(out.get("oneOf").is_none());
        let any_of = out["anyOf"].as_array().unwrap();
        assert_eq!(any_of.len(), 2);
        assert_eq!(any_of[0]["type"], "string");
        assert_eq!(any_of[1]["type"], "integer");
    }

    #[test]
    fn nested_properties_recursively_transformed() {
        let input = schema(json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": { "id": { "type": "integer", "minimum": 0 } },
                        "additionalProperties": true
                    },
                    "maxItems": 10
                }
            }
        }));

        let out = transform_schema(input);

        // Top-level object
        assert_eq!(out["additionalProperties"], json!(false));

        // The array property
        let items_prop = out["properties"]["items"].as_object().unwrap();
        assert!(items_prop.get("maxItems").is_none());

        // The nested object inside the array
        let nested = items_prop["items"].as_object().unwrap();
        assert_eq!(nested["additionalProperties"], json!(false));

        // The integer property's minimum should be in description
        let id_prop = nested["properties"]["id"].as_object().unwrap();
        assert!(id_prop.get("minimum").is_none());
        let desc = id_prop["description"].as_str().unwrap();
        assert!(
            desc.contains("minimum"),
            "nested constraint in description: {desc}"
        );
    }

    /// Mirrors the example from Anthropic's Python SDK docstring.
    #[test]
    fn sdk_docstring_example() {
        let input = schema(json!({
            "type": "integer",
            "minimum": 1,
            "maximum": 10,
            "description": "A number"
        }));

        let out = transform_schema(input);
        assert_eq!(out["type"], "integer");
        let desc = out["description"].as_str().unwrap();
        assert!(desc.starts_with("A number"));
        assert!(desc.contains("minimum: 1"));
        assert!(desc.contains("maximum: 10"));
    }

    /// The `title_schema` used by the title generator should survive
    /// transformation.
    #[test]
    fn title_schema_transforms_cleanly() {
        let input = crate::title::title_schema(3);
        let out = transform_schema(input);

        assert_eq!(out["type"], "object");
        assert_eq!(out["additionalProperties"], json!(false));
        assert_eq!(out["required"], json!(["titles"]));

        let titles = out["properties"]["titles"].as_object().unwrap();
        assert_eq!(titles["type"], "array");
        // minItems 1 is kept but > 1 is moved to description
        assert!(titles.get("minItems").is_none());
        assert!(titles.get("maxItems").is_none());
        let desc = titles["description"].as_str().unwrap();
        assert!(
            desc.contains("minItems"),
            "should contain minItems hint: {desc}"
        );
        assert!(
            desc.contains("maxItems"),
            "should contain maxItems hint: {desc}"
        );
    }
}

#[test]
fn test_resolve_cache_control_off_disables_caching() {
    assert_eq!(resolve_cache_control(CachePolicy::Off), None);
}

#[test]
fn test_resolve_cache_control_short_requests_explicit_5m() {
    let cc = resolve_cache_control(CachePolicy::Short).unwrap();
    assert_eq!(cc.kind, types::CacheControlKind::Ephemeral);
    assert_eq!(cc.ttl, Some(types::CacheControlTtl::Ttl5Minutes));
}

#[test]
fn test_resolve_cache_control_long_requests_1h() {
    let cc = resolve_cache_control(CachePolicy::Long).unwrap();
    assert_eq!(cc.ttl, Some(types::CacheControlTtl::Ttl1Hour));
}

#[test]
fn test_resolve_cache_control_custom_rounds_at_30_minutes() {
    let ttl = |p| resolve_cache_control(p).unwrap().ttl;

    // Below the 30-minute threshold rounds down to 5m.
    assert_eq!(
        ttl(CachePolicy::Custom(Duration::from_mins(10))),
        Some(types::CacheControlTtl::Ttl5Minutes)
    );
    // Exactly 30 minutes rounds up to 1h.
    assert_eq!(
        ttl(CachePolicy::Custom(Duration::from_mins(30))),
        Some(types::CacheControlTtl::Ttl1Hour)
    );
    // Above 30 minutes rounds up to 1h.
    assert_eq!(
        ttl(CachePolicy::Custom(Duration::from_hours(1))),
        Some(types::CacheControlTtl::Ttl1Hour)
    );
}
