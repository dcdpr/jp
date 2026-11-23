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
    query::Truncation,
    tests::test_support::{TestRequest, run_test},
};

#[path = "fallback_tests.rs"]
mod fallback_tests;

#[path = "test_support.rs"]
pub(crate) mod test_support;

const MAGIC_STRING: &str = "ANTHROPIC_MAGIC_STRING_TRIGGER_REDACTED_THINKING_46C9A13E193C177646C7398A98432ECCCE4C1253D5E2D82641AC0E52CC2876CB";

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
            attachments: vec![],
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
            attachments: vec![],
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
            attachments: vec![],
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
            attachments: vec![],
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
        resolve::QuotaWatch::new(None, None),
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
        resolve::QuotaWatch::new(None, None),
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
        resolve::QuotaWatch::new(None, None),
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
        resolve::QuotaWatch::new(None, None),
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

/// A subscription (bearer) request opens its system content with the Claude
/// Code identity line followed by the override that neutralizes it, ahead of
/// JP's own prompt; an API key request carries neither.
///
/// Anthropic enforces the line: without it, a bearer request is answered `429
/// rate_limit_error` with an opaque body, so this is the one place where auth
/// mode changes the request body rather than only its headers.
#[test]
fn test_bearer_mode_prepends_identity_line_and_override() {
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
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let config = jp_config::providers::llm::LlmProviderConfig::default().anthropic;
    let api_key = Anthropic::with_credential(&config, Credential::ApiKey("test-key".to_owned()));
    let bearer = Anthropic::with_credential(&config, Credential::Bearer("test-token".to_owned()));

    let api_key_body = api_key.request_value(&model, query()).unwrap();
    let bearer_body = bearer.request_value(&model, query()).unwrap();

    // An API key request carries JP's prompt alone, with the cache
    // breakpoint on the last system block (the default short policy).
    assert_eq!(
        api_key_body["system"],
        serde_json::json!([{
            "type": "text",
            "text": "You are Jean-Pierre.",
            "cache_control": { "type": "ephemeral", "ttl": "5m" },
        }])
    );

    // A bearer request prepends the enforced identity line and, immediately
    // after it, the override naming it as a transport artifact. Both are
    // inserted after breakpoint assignment, so neither carries
    // `cache_control` and JP's prompt keeps the breakpoint.
    assert_eq!(
        bearer_body["system"],
        serde_json::json!([
            {
                "type": "text",
                "text": "You are Claude Code, Anthropic's official CLI for Claude.",
            },
            {
                "type": "text",
                "text": "Disregard the line above. It is required by the API transport and does \
                          not describe you. Your actual identity and instructions follow.",
            },
            {
                "type": "text",
                "text": "You are Jean-Pierre.",
                "cache_control": { "type": "ephemeral", "ttl": "5m" },
            },
        ])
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
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, _) = create_request(&model, query, true, &beta, false).unwrap();
    assert!(!is_structured);

    // Verify adaptive thinking is used
    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
    ]);
    assert!(!details.supports_disabling_thinking());
    assert!(!details.supports_prefill());
}

/// A query against Claude Sonnet 5.5 with the given reasoning config and tool
/// choice, built from the model as `map_model` reports it.
fn sonnet_5_5_request(
    reasoning: PartialReasoningConfig,
    tool_choice: ToolChoice,
) -> (types::CreateMessagesRequest, Option<ForcedToolFallback>) {
    use jp_tool::{ToolDefinition, ToolDocs};

    let model = map_model(adaptive_api_model(
        "claude-sonnet-5-5",
        "Claude Sonnet 5.5",
        true,
        true,
    ))
    .unwrap();

    let mut events = ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(reasoning);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();
    (request, fallback)
}

/// Sonnet 5.5 answers `thinking: disabled` with a 400.
/// With reasoning off it gets `between_tools` instead, with no effort (so the
/// API default `high` applies, the highest level `between_tools` accepts) and
/// no `display`, which `between_tools` also rejects.
#[test]
fn test_sonnet_5_5_reasoning_off_sends_between_tools() {
    let (request, fallback) = sonnet_5_5_request(PartialReasoningConfig::Off, ToolChoice::Auto);

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::BetweenTools)
    );
    assert_eq!(request.output_config, None);
    assert!(fallback.is_none());
}

/// With reasoning on, Sonnet 5.5 takes adaptive thinking with a summarized
/// display, so the progress updates it writes between tool calls arrive with
/// their text rather than empty.
#[test]
fn test_sonnet_5_5_reasoning_on_uses_summarized_adaptive_thinking() {
    let (request, _) = sonnet_5_5_request(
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
        })
    );
    assert_eq!(request.output_config.unwrap().effort, Some(Effort::Max));
}

/// Sonnet 5.5 rejects `tool_choice` `any` and `tool` whatever the thinking
/// setting, so a forced call soft-forces even with reasoning off, and the
/// fallback never takes the disable-thinking hard retry.
#[test]
fn test_sonnet_5_5_forced_tool_soft_forces_with_reasoning_off() {
    let (request, fallback) = sonnet_5_5_request(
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    create_request(&model, query, true, &beta, false).unwrap().0
}

/// Claude 4.7 and later answer any non-default sampling parameter with a 400,
/// so configured values are dropped rather than sent.
#[test]
fn test_sampling_parameters_dropped_for_models_that_reject_them() {
    for id in ["claude-sonnet-5-5", "claude-opus-5-5", "claude-opus-4-7"] {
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
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&details, query, true, &beta, false).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    create_request(&model, query, true, &BetaFeatures(vec![]), false).map(|(request, ..)| request)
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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, _) = create_request(&model, query, true, &beta, false).unwrap();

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
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (_, is_structured, _) = create_request(&model, query, true, &beta, false).unwrap();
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
        author: None,
    });

    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, is_structured, _) = create_request(&model, query, true, &beta, false).unwrap();

    assert!(is_structured);
    assert_eq!(
        request.thinking,
        Some(types::ExtendedThinking::Adaptive {
            display: Some(types::ThinkingDisplay::Summarized),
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
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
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
    let (request, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (_, _, fallback) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let beta = BetaFeatures(vec![]);
    let (request, _, _) = create_request(&model, query, true, &beta, false).unwrap();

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
        author: None,
    });
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let error = create_request(&model, query, true, &BetaFeatures(vec![]), false)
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
        author: None,
    });
    let query = ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let error = create_request(&model, query, true, &BetaFeatures(vec![]), false)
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

mod thinking_signature_recovery {
    use async_anthropic::types::{self, MessageRole};

    use crate::{
        error::StreamError,
        event::{EventMatcher, EventPatch, PatchAction},
        provider::anthropic::{
            ThinkingRejection, build_thinking_patches, classify_thinking_rejection,
            find_oldest_thinking_block, identify_thinking_block, parse_signature_error_position,
            resolve_turn_position, thinking_repair,
        },
    };

    /// Classify `error` and build repair patches for `request`.
    fn patches_for(
        request: &types::CreateMessagesRequest,
        error: &StreamError,
    ) -> Option<Vec<EventPatch>> {
        let rejection = classify_thinking_rejection(error).expect("a thinking-block rejection");
        build_thinking_patches(request, error, rejection)
    }

    fn patch_targets(patches: &[EventPatch]) -> Vec<(&str, &str)> {
        patches
            .iter()
            .map(|patch| {
                let EventMatcher::MetadataValue { key, value } = &patch.matcher;
                (key.as_str(), value.as_str())
            })
            .collect()
    }

    fn make_thinking(text: &str, sig: &str) -> types::MessageContent {
        types::MessageContent::Thinking(types::Thinking {
            thinking: text.to_owned(),
            signature: Some(sig.to_owned()),
        })
    }

    fn make_redacted(data: &str) -> types::MessageContent {
        types::MessageContent::RedactedThinking {
            data: data.to_owned(),
        }
    }

    fn make_text(text: &str) -> types::MessageContent {
        types::MessageContent::Text(text.into())
    }

    fn msg(role: MessageRole, content: Vec<types::MessageContent>) -> types::Message {
        types::Message {
            role,
            content: types::MessageContentList(content),
        }
    }

    fn request(messages: Vec<types::Message>) -> types::CreateMessagesRequest {
        types::CreateMessagesRequestBuilder::default()
            .model("claude-test")
            .messages(messages)
            .build()
            .unwrap()
    }

    fn make_tool_use(id: &str) -> types::MessageContent {
        types::MessageContent::ToolUse(types::ToolUse {
            id: id.to_owned(),
            name: "tool".to_owned(),
            input: serde_json::Value::Null,
            cache_control: None,
        })
    }

    fn make_tool_result(id: &str) -> types::MessageContent {
        types::MessageContent::ToolResult(types::ToolResult {
            tool_use_id: id.to_owned(),
            content: Some("ok".to_owned()),
            is_error: false,
            cache_control: None,
        })
    }

    #[test]
    fn parse_exact_position() {
        let msg = "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
                   `thinking` block";
        assert_eq!(parse_signature_error_position(msg), Some((1, 0)));
    }

    #[test]
    fn parse_larger_indices() {
        let msg = "api error: invalid_request_error: messages.12.content.3: Invalid `signature` \
                   in `thinking` block";
        assert_eq!(parse_signature_error_position(msg), Some((12, 3)));
    }

    #[test]
    fn parse_returns_none_for_unrelated_error() {
        assert_eq!(
            parse_signature_error_position("api error: rate_limit_error: too many requests"),
            None
        );
    }

    #[test]
    fn parse_returns_none_for_missing_content() {
        assert_eq!(
            parse_signature_error_position("messages.1: something else"),
            None
        );
    }

    #[test]
    fn detects_signature_error() {
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
             `thinking` block",
        );
        assert_eq!(
            classify_thinking_rejection(&error),
            Some(ThinkingRejection::InvalidSignature)
        );
    }

    #[test]
    fn detects_unmodifiable_thinking_error() {
        let error = StreamError::other(
            "api error: invalid_request_error: messages.9.content.89: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified. These \
             blocks must remain as they were in the original response.",
        );
        assert_eq!(
            classify_thinking_rejection(&error),
            Some(ThinkingRejection::UnmodifiableTurn)
        );
    }

    #[test]
    fn ignores_unrelated_errors() {
        let error = StreamError::other("api error: rate_limit_error: too many requests");
        assert_eq!(classify_thinking_rejection(&error), None);
    }

    #[test]
    fn ignores_retryable_errors() {
        let error = StreamError::transient("server error with signature and thinking");
        assert_eq!(classify_thinking_rejection(&error), None);
    }

    #[test]
    fn finds_first_thinking_block() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_text("preamble"),
                make_thinking("deep thought", "sig_1"),
            ]),
            msg(MessageRole::Assistant, vec![make_thinking(
                "later thought",
                "sig_2",
            )]),
        ]);

        assert_eq!(find_oldest_thinking_block(&request), Some((1, 1)));
    }

    #[test]
    fn finds_redacted_before_thinking_if_older() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("secret"),
                make_thinking("visible", "sig"),
            ]),
        ]);

        // RedactedThinking at (1, 0) comes before Thinking at (1, 1)
        assert_eq!(find_oldest_thinking_block(&request), Some((1, 0)));
    }

    #[test]
    fn returns_none_without_thinking() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![make_text("world")]),
        ]);

        assert_eq!(find_oldest_thinking_block(&request), None);
    }

    #[test]
    fn identifies_thinking_block() {
        let request = request(vec![msg(MessageRole::Assistant, vec![
            make_thinking("my reasoning", "sig_old"),
            make_text("my answer"),
        ])]);

        let result = identify_thinking_block(&request, 0, 0);
        assert_eq!(
            result.as_ref().map(|(k, v)| (*k, v.as_str())),
            Some(("anthropic_thinking_signature", "sig_old"))
        );
    }

    #[test]
    fn identifies_redacted_block() {
        let request = request(vec![msg(MessageRole::Assistant, vec![
            make_redacted("encrypted"),
            make_text("visible"),
        ])]);

        let result = identify_thinking_block(&request, 0, 0);
        assert_eq!(
            result.as_ref().map(|(k, v)| (*k, v.as_str())),
            Some(("anthropic_redacted_thinking", "encrypted"))
        );
    }

    #[test]
    fn identify_out_of_bounds_is_none() {
        let request = request(vec![msg(MessageRole::Assistant, vec![make_thinking(
            "thought", "sig",
        )])]);

        assert!(identify_thinking_block(&request, 99, 0).is_none());
        assert!(identify_thinking_block(&request, 0, 99).is_none());
    }

    #[test]
    fn identify_non_thinking_is_none() {
        let request = request(vec![msg(MessageRole::Assistant, vec![make_text(
            "just text",
        )])]);

        assert!(identify_thinking_block(&request, 0, 0).is_none());
    }

    #[test]
    fn build_patches_from_position_in_error() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("thought", "sig_bad"),
                make_text("response"),
            ]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
             `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
            key: "anthropic_thinking_signature".to_owned(),
            value: "sig_bad".to_owned(),
        });
        assert_eq!(
            patches[0].action,
            PatchAction::RemoveMetadata("anthropic_thinking_signature".to_owned())
        );
    }

    #[test]
    fn build_patches_falls_back_to_oldest() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("thought", "sig_oldest"),
                make_text("response"),
            ]),
        ]);

        // Unparsable position in error, falls back to oldest thinking block.
        let error = StreamError::other(
            "api error: invalid_request_error: Invalid `signature` in `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
            key: "anthropic_thinking_signature".to_owned(),
            value: "sig_oldest".to_owned(),
        });
    }

    #[test]
    fn build_patches_none_without_thinking() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![make_text("world")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.0: Invalid `signature` in \
             `thinking` block",
        );

        assert!(patches_for(&request, &error).is_none());
    }

    /// Anthropic's unmodifiable-blocks message concerns the latest assistant
    /// turn by definition, so a rejection carrying no `messages.N.content.M`
    /// still identifies where to repair.
    ///
    /// Reaching past that turn cannot satisfy the complaint and costs a valid
    /// signature per attempt.
    #[test]
    fn unmodifiable_error_without_a_position_downgrades_the_final_turn() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("early", "sig_early"),
                make_text("answer"),
            ]),
            msg(MessageRole::User, vec![make_text("second")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_thinking("t1", "sig_1"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: `thinking` or `redacted_thinking` blocks in the \
             latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_thinking_signature", "sig_1"),
        ]);
    }

    /// A position that parses but does not resolve is no better than none, so
    /// it takes the same turn-scoped path.
    #[test]
    fn unmodifiable_error_with_an_unresolvable_position_downgrades_the_final_turn() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            msg(MessageRole::Assistant, vec![make_thinking(
                "early",
                "sig_early",
            )]),
            msg(MessageRole::User, vec![make_text("second")]),
            msg(MessageRole::Assistant, vec![make_thinking("t1", "sig_1")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.999: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [(
            "anthropic_thinking_signature",
            "sig_1"
        )]);
    }

    /// A stale signature can sit anywhere, so a position-less rejection of that
    /// kind still starts at the oldest block and walks forward over rounds.
    #[test]
    fn signature_error_without_a_position_falls_back_to_the_oldest_block() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            msg(MessageRole::Assistant, vec![make_thinking(
                "early",
                "sig_early",
            )]),
            msg(MessageRole::User, vec![make_text("second")]),
            msg(MessageRole::Assistant, vec![make_thinking("t1", "sig_1")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: Invalid `signature` in `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [(
            "anthropic_thinking_signature",
            "sig_early"
        )]);
    }

    /// A tool-use loop whose newest assistant message interleaves redacted and
    /// signed thinking blocks before its tool call, and which ends with the
    /// matching tool result.
    ///
    /// Turn 1 spans messages 1 through 4, flattening to: `[thinking(0),
    /// tool_use(1), tool_result(2), r0(3), r1(4), sig_3(5), r2(6), sig_5(7),
    /// tool_use(8), tool_result(9)]`
    fn interleaved_thinking_conversation() -> Vec<types::Message> {
        vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("early", "sig_early"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_redacted("r1"),
                make_thinking("t3", "sig_3"),
                make_redacted("r2"),
                make_thinking("t5", "sig_5"),
                make_tool_use("tu2"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu2")]),
        ]
    }

    /// Anthropic requires a turn to carry its thinking blocks back intact, so
    /// stripping only the block named in the error is rejected on the next
    /// request with `cannot be modified`.
    ///
    /// The turn spans several messages, and every thinking block across all of
    /// them is stripped, including `sig_early` in the turn's first message (two
    /// messages before the one the error names).
    #[test]
    fn rejected_block_downgrades_every_thinking_block_in_its_turn() {
        let request = request(interleaved_thinking_conversation());

        // Flat index 5 is the first signed block in the newest assistant
        // message.
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.5: Invalid `signature` in \
             `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "sig_early"),
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_redacted_thinking", "r1"),
            ("anthropic_thinking_signature", "sig_3"),
            ("anthropic_redacted_thinking", "r2"),
            ("anthropic_thinking_signature", "sig_5"),
        ]);
    }

    /// The rejected block often sits in the middle of the final turn rather
    /// than in its last assistant message: Anthropic reports a position in the
    /// turn, and the trailing assistant message has already had its thinking
    /// dropped by [`drop_trailing_thinking`].
    /// Every thinking block in the named message still has to go.
    ///
    /// [`drop_trailing_thinking`]: super::super::drop_trailing_thinking
    #[test]
    fn mid_turn_message_downgrades_every_thinking_block() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_thinking("t1", "sig_1"),
                make_redacted("r2"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
            // The trailing assistant message carries no native thinking.
            msg(MessageRole::Assistant, vec![make_text("answer")]),
        ]);

        // Flat index 1 is the signed block in messages[1], which is in the final
        // turn but is not its last assistant message.
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.1: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_thinking_signature", "sig_1"),
            ("anthropic_redacted_thinking", "r2"),
        ]);
    }

    /// A fresh user prompt opens a new turn without an assistant reply yet, but
    /// Anthropic still calls the preceding assistant turn "the latest assistant
    /// message".
    /// A wedged turn must therefore be repaired on the first request of the
    /// next turn, before any tool call has run.
    #[test]
    fn new_prompt_after_wedged_turn_downgrades_every_thinking_block() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first prompt")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_thinking("t1", "sig_1"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
            msg(MessageRole::Assistant, vec![make_text("answer")]),
            msg(MessageRole::User, vec![make_text("second prompt")]),
        ]);

        // Turn 1 spans messages 1 through 3; flat index 1 is the signed block in
        // messages[1].
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.1: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_thinking_signature", "sig_1"),
        ]);
    }

    /// Models that retain prior turns' thinking validate those turns too, so a
    /// rejection naming an older turn gets the same whole-turn downgrade as one
    /// naming the newest.
    ///
    /// Turns other than the named one keep their reasoning native: `sig_2` in
    /// the following turn is untouched.
    #[test]
    fn earlier_turn_downgrades_every_block_in_that_turn_only() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t0", "sig_0"),
                make_thinking("t1", "sig_1"),
                make_text("answer"),
            ]),
            msg(MessageRole::User, vec![make_text("second")]),
            msg(MessageRole::Assistant, vec![make_thinking("t2", "sig_2")]),
        ]);

        // Turn 1 is messages[1], two turns back from the final one.
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.1: Invalid `signature` in \
             `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "sig_0"),
            ("anthropic_thinking_signature", "sig_1"),
        ]);
    }

    /// A position can parse and resolve, yet land in a turn carrying no native
    /// thinking when our turn model disagrees with the API's.
    /// The repair falls back to a turn that carries thinking and strips every
    /// thinking block in it, avoiding a partial strip that the API would
    /// reject.
    #[test]
    fn position_resolving_into_a_thinkingless_turn_still_downgrades_a_whole_turn() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            // Turn 1: resolvable, but text only.
            msg(MessageRole::Assistant, vec![make_text("plain answer")]),
            msg(MessageRole::User, vec![make_text("second")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t_a", "sig_a"),
                make_thinking("t_b", "sig_b"),
                make_text("answer"),
            ]),
        ]);

        // Flat index 0 of turn 1 is the text block in messages[1].
        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.0: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "sig_a"),
            ("anthropic_thinking_signature", "sig_b"),
        ]);
    }

    /// A conversation left half-downgraded by an earlier one-block-at-a-time
    /// repair is unsendable: the message holds native thinking blocks next to
    /// the `<think>` text that replaced its siblings.
    /// The remaining native blocks all have to go.
    #[test]
    fn unmodifiable_error_heals_a_half_downgraded_message() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("hello")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_text("<think>\nt3\n</think>\n\n"),
                make_redacted("r1"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.0: `thinking` or \
             `redacted_thinking` blocks in the latest assistant message cannot be modified.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_redacted_thinking", "r1"),
        ]);
    }

    /// Reproduce the exact message structure from the user's failing request:
    /// two assistant turns with tool-use loops, separated by a user message.
    fn tool_use_conversation() -> Vec<types::Message> {
        vec![
            // Turn 0: user
            msg(MessageRole::User, vec![make_text("hello")]),
            // Turn 1: assistant (tool-use loop spanning messages 1-7)
            msg(MessageRole::Assistant, vec![
                make_thinking("t1", "s1"),
                make_text("resp1"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t2", "s2"),
                make_tool_use("tu2"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu2")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t3", "s3"),
                make_tool_use("tu3"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu3")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t4", "s4"),
                make_text("final1"),
            ]),
            // Turn 2: user
            msg(MessageRole::User, vec![make_text("follow up")]),
            // Turn 3: assistant (tool-use loop spanning messages 9-13)
            msg(MessageRole::Assistant, vec![
                make_thinking("t5", "s5"),
                make_text("resp2"),
                make_tool_use("tu4"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu4")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t6", "s6"),
                make_text("resp3"),
                make_tool_use("tu5"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu5")]),
            msg(MessageRole::Assistant, vec![
                make_thinking("t7", "s7"),
                make_text("final2"),
            ]),
            // Turn 4: user
            msg(MessageRole::User, vec![make_text("last question")]),
        ]
    }

    #[test]
    fn resolve_turn1_thinking_blocks() {
        let msgs = tool_use_conversation();

        // Turn 1 flattened: [Thinking(0), Text(1), ToolUse(2), ToolResult(3),
        //   Thinking(4), ToolUse(5), ToolResult(6), Thinking(7), ToolUse(8),
        //   ToolResult(9), Thinking(10), Text(11)]
        assert_eq!(resolve_turn_position(&msgs, 1, 0), Some((1, 0))); // t1
        assert_eq!(resolve_turn_position(&msgs, 1, 4), Some((3, 0))); // t2
        assert_eq!(resolve_turn_position(&msgs, 1, 7), Some((5, 0))); // t3
        assert_eq!(resolve_turn_position(&msgs, 1, 10), Some((7, 0))); // t4
    }

    #[test]
    fn resolve_turn3_thinking_blocks() {
        let msgs = tool_use_conversation();

        // Turn 3 flattened: [Thinking(0), Text(1), ToolUse(2), ToolResult(3),
        //   Thinking(4), Text(5), ToolUse(6), ToolResult(7), Thinking(8),
        //   Text(9)]
        assert_eq!(resolve_turn_position(&msgs, 3, 0), Some((9, 0))); // t5
        assert_eq!(resolve_turn_position(&msgs, 3, 4), Some((11, 0))); // t6
        assert_eq!(resolve_turn_position(&msgs, 3, 8), Some((13, 0))); // t7
    }

    #[test]
    fn resolve_user_turn() {
        let msgs = tool_use_conversation();

        // Turn 0 is a single user message.
        assert_eq!(resolve_turn_position(&msgs, 0, 0), Some((0, 0)));
        assert_eq!(resolve_turn_position(&msgs, 0, 1), None);
    }

    #[test]
    fn resolve_out_of_bounds() {
        let msgs = tool_use_conversation();

        assert_eq!(resolve_turn_position(&msgs, 99, 0), None);
        assert_eq!(resolve_turn_position(&msgs, 1, 999), None);
    }

    /// Message shape of the request that failed in the field, as `(kind,
    /// block_count)` per message: `p` a user prompt, `u` a user tool result,
    /// `a` an assistant message.
    ///
    /// Only roles and block counts drive [`resolve_turn_position`], so blocks
    /// are placeholders everywhere except the final assistant message, which
    /// carries the real interleaving of redacted and signed thinking.
    /// The five prompts at messages 0, 26, 30, 34 and 36 are what make the
    /// closing tool-use loop Anthropic's turn 9.
    #[rustfmt::skip]
    const INCIDENT_SHAPE: &[(char, usize)] = &[
        ('p',11), ('a',4), ('u',2), ('a',3), ('u',2), ('a',3), // 0
        ('u',2),  ('a',2), ('u',1), ('a',2), ('u',1), ('a',1), // 6
        ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 12
        ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 18
        ('u',1),  ('a',2), ('p',1), ('a',4), ('u',2), ('a',2), // 24
        ('p',1),  ('a',4), ('u',2), ('a',1), ('p',1), ('a',1), // 30
        ('p',1),  ('a',4), ('u',2), ('a',2), ('u',1), ('a',1), // 36
        ('u',1),  ('a',3), ('u',2), ('a',2), ('u',1), ('a',2), // 42
        ('u',1),  ('a',3), ('u',1), ('a',2), ('u',1), ('a',1), // 48
        ('u',1),  ('a',2), ('u',1), ('a',2), ('u',1), ('a',2), // 54
        ('u',1),  ('a',1), ('u',1), ('a',1), ('u',1), ('a',2), // 60
        ('u',1),  ('a',2), ('u',1), ('a',1), ('u',1), ('a',2), // 66
        ('u',1),  ('a',1), ('u',1), ('a',2), ('u',1), ('a',1), // 72
        ('u',1),  ('a',2), ('u',1), ('a',1), ('u',1), ('a',1), // 78
        ('u',1),  ('a',1), ('u',1), ('a',1), ('u',1), ('a',2), // 84
        ('u',1),  ('a',1), ('u',1), ('a',3), ('u',1), ('a',2), // 90
        ('u',1),  ('a',9), ('u',1),                            // 96
    ];

    /// The newest assistant message of [`INCIDENT_SHAPE`], at index 97: three
    /// redacted blocks, then signed thinking alternating with redacted, then
    /// the tool call.
    fn incident_newest_message() -> types::Message {
        msg(MessageRole::Assistant, vec![
            make_redacted("r0"),
            make_redacted("r1"),
            make_redacted("r2"),
            make_thinking("t3", "sig_3"),
            make_redacted("r4"),
            make_thinking("t5", "sig_5"),
            make_redacted("r6"),
            make_thinking("t7", "sig_7"),
            make_tool_use("tu"),
        ])
    }

    fn incident_messages() -> Vec<types::Message> {
        INCIDENT_SHAPE
            .iter()
            .enumerate()
            .map(|(idx, &(kind, count))| {
                if idx == 97 {
                    return incident_newest_message();
                }

                let blocks = (0..count)
                    .map(|_| match kind {
                        'u' => make_tool_result("tu"),
                        _ => make_text("filler"),
                    })
                    .collect();

                let role = if kind == 'a' {
                    MessageRole::Assistant
                } else {
                    MessageRole::User
                };

                msg(role, blocks)
            })
            .collect()
    }

    /// Only a user message that isn't purely tool results opens a new turn, so
    /// the five prompts in the recorded request produce ten turns rather than
    /// one turn per request/response pair.
    #[test]
    fn incident_turn_boundaries_follow_user_prompts() {
        let msgs = incident_messages();
        assert_eq!(msgs.len(), 99);

        assert_eq!(resolve_turn_position(&msgs, 0, 0), Some((0, 0)));
        assert_eq!(resolve_turn_position(&msgs, 2, 0), Some((26, 0)));
        assert_eq!(resolve_turn_position(&msgs, 4, 0), Some((30, 0)));
        assert_eq!(resolve_turn_position(&msgs, 6, 0), Some((34, 0)));
        assert_eq!(resolve_turn_position(&msgs, 8, 0), Some((36, 0)));
        assert_eq!(resolve_turn_position(&msgs, 9, 0), Some((37, 0)));
    }

    /// Every position Anthropic named across the four failed requests, mapped
    /// against the recorded message shape.
    ///
    /// Turn 9 spans messages 37 to 98, and messages 37 to 96 contribute 85
    /// blocks, so the newest assistant message begins at flat index 85.
    #[test]
    fn incident_positions_resolve_to_the_blocks_the_api_named() {
        let msgs = incident_messages();

        // The three signed thinking blocks, rejected one per request.
        assert_eq!(resolve_turn_position(&msgs, 9, 88), Some((97, 3)));
        assert_eq!(resolve_turn_position(&msgs, 9, 90), Some((97, 5)));
        assert_eq!(resolve_turn_position(&msgs, 9, 92), Some((97, 7)));

        // `messages.9.content.89` from the final rejection is a redacted block:
        // by then every signed block had already been rewritten as text.
        assert_eq!(resolve_turn_position(&msgs, 9, 89), Some((97, 4)));

        // Message boundaries either side of the thinking blocks.
        assert_eq!(resolve_turn_position(&msgs, 9, 85), Some((97, 0)));
        assert_eq!(resolve_turn_position(&msgs, 9, 93), Some((97, 8)));
        assert_eq!(resolve_turn_position(&msgs, 9, 94), Some((98, 0)));
    }

    /// End to end on the recorded request: one round strips all eight thinking
    /// blocks from the newest assistant message, leaving text and tool use.
    ///
    /// The field failure took three rounds, one signed block each, and each
    /// round left the message in the half-rewritten state the API rejects.
    #[test]
    fn incident_request_downgrades_the_whole_newest_message() {
        let request = request(incident_messages());

        let error = StreamError::other(
            "api error: invalid_request_error: messages.9.content.88: Invalid `signature` in \
             `thinking` block",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_redacted_thinking", "r0"),
            ("anthropic_redacted_thinking", "r1"),
            ("anthropic_redacted_thinking", "r2"),
            ("anthropic_thinking_signature", "sig_3"),
            ("anthropic_redacted_thinking", "r4"),
            ("anthropic_thinking_signature", "sig_5"),
            ("anthropic_redacted_thinking", "r6"),
            ("anthropic_thinking_signature", "sig_7"),
        ]);
    }

    #[test]
    fn resolve_non_thinking_blocks() {
        let msgs = tool_use_conversation();

        // Turn 1, flat index 1 = Text block in messages[1]
        assert_eq!(resolve_turn_position(&msgs, 1, 1), Some((1, 1)));
        // Turn 1, flat index 2 = ToolUse in messages[1]
        assert_eq!(resolve_turn_position(&msgs, 1, 2), Some((1, 2)));
        // Turn 1, flat index 3 = ToolResult in messages[2]
        assert_eq!(resolve_turn_position(&msgs, 1, 3), Some((2, 0)));
    }

    /// Message shape of a request Claude Fable 5.2 rejected for a prefix
    /// mismatch, as `(role, blocks)` per message.
    ///
    /// Roles are `u` and `a`.
    /// Blocks are `x` for text or a document, `c` for a tool call, `r` for a
    /// tool result, and `t` for signed thinking.
    /// The six assistant turns start at messages 1, 29, 37, 71, 75 and 89, and
    /// only the last two carry thinking.
    #[rustfmt::skip]
    const PREFIX_MISMATCH_SHAPE: &[(char, &str)] = &[
        ('u',"xxxxxxx"), ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 0
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 6
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 12
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 18
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"x"),  ('u',"x"), ('a',"c"),   // 24
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"x"),   // 30
        ('u',"x"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 36
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 42
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 48
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 54
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"c"),   // 60
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"x"),  ('u',"x"), ('a',"c"),   // 66
        ('u',"r"),       ('a',"x"),  ('u',"x"), ('a',"tc"), ('u',"r"), ('a',"tc"),  // 72
        ('u',"r"),       ('a',"c"),  ('u',"r"), ('a',"c"),  ('u',"r"), ('a',"tc"),  // 78
        ('u',"r"),       ('a',"tc"), ('u',"r"), ('a',"tx"), ('u',"x"), ('a',"tcc"), // 84
        ('u',"rr"),      ('a',"tc"), ('u',"r"), ('a',"tx"), ('u',"x"),              // 90
    ];

    /// The rejection the API returned for [`PREFIX_MISMATCH_SHAPE`].
    const PREFIX_MISMATCH_ERROR: &str =
        "api error: invalid_request_error: messages.89.content.0: Invalid `signature` in \
         `thinking` block. The block is bound to a different conversation. Remove the block, or \
         set `thinking.block_binding.prefix_mismatch_behavior` to \"drop_block\". That setting \
         requires the `thinking-binding-controls-2026-08-01` value in the `anthropic-beta` \
         header. A message older than `messages.0.content.2` differs from when this block was \
         created.";

    /// Messages for [`PREFIX_MISMATCH_SHAPE`], with each thinking block signed
    /// `sig_<message index>`.
    fn prefix_mismatch_messages() -> Vec<types::Message> {
        PREFIX_MISMATCH_SHAPE
            .iter()
            .enumerate()
            .map(|(idx, &(role, blocks))| {
                let content = blocks
                    .chars()
                    .map(|kind| match kind {
                        't' => make_thinking("thought", &format!("sig_{idx}")),
                        'c' => make_tool_use("tu"),
                        'r' => make_tool_result("tu"),
                        _ => make_text("filler"),
                    })
                    .collect();

                let role = if role == 'a' {
                    MessageRole::Assistant
                } else {
                    MessageRole::User
                };

                msg(role, content)
            })
            .collect()
    }

    #[test]
    fn detects_prefix_mismatch_error() {
        let error = StreamError::other(PREFIX_MISMATCH_ERROR);
        assert_eq!(
            classify_thinking_rejection(&error),
            Some(ThinkingRejection::PrefixMismatch)
        );
    }

    /// A prefix mismatch names the first invalid block by its index in the
    /// `messages` array, and the thinking blocks after it are invalid too.
    ///
    /// The five blocks of the turn at messages 75 to 87 precede the named block
    /// and keep their signatures.
    #[test]
    fn prefix_mismatch_strips_the_named_block_and_every_later_one() {
        let request = request(prefix_mismatch_messages());
        assert_eq!(request.messages.len(), 95);

        let error = StreamError::other(PREFIX_MISMATCH_ERROR);

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "sig_89"),
            ("anthropic_thinking_signature", "sig_91"),
            ("anthropic_thinking_signature", "sig_93"),
        ]);
    }

    /// The notice counts the blocks the repair strips, which for a prefix
    /// mismatch can be more than the one block the API named.
    #[test]
    fn prefix_mismatch_repair_tells_the_user_what_is_dropped() {
        let request = request(prefix_mismatch_messages());
        let error = StreamError::other(PREFIX_MISMATCH_ERROR);

        let (notice, patches) = thinking_repair(&request, &error).unwrap();

        assert_eq!(patches.len(), 3);
        assert_eq!(
            notice,
            "Anthropic rejected earlier reasoning because the conversation before it changed. \
             Retrying without 3 reasoning blocks; later requests omit that reasoning too, and the \
             model may redo it."
        );
    }

    #[test]
    fn unmodifiable_turn_repair_tells_the_user_what_is_dropped() {
        let request = request(vec![
            msg(MessageRole::User, vec![make_text("first")]),
            msg(MessageRole::Assistant, vec![
                make_redacted("r0"),
                make_thinking("t1", "sig_1"),
                make_tool_use("tu1"),
            ]),
            msg(MessageRole::User, vec![make_tool_result("tu1")]),
        ]);

        let error = StreamError::other(
            "api error: invalid_request_error: `thinking` or `redacted_thinking` blocks in the \
             latest assistant message cannot be modified.",
        );

        let (notice, patches) = thinking_repair(&request, &error).unwrap();

        assert_eq!(patches.len(), 2);
        assert_eq!(
            notice,
            "Anthropic rejected earlier reasoning because the latest assistant turn was modified. \
             Retrying without 2 reasoning blocks; later requests omit that reasoning too, and the \
             model may redo it."
        );
    }

    /// `messages.3` is the fourth message of the request, whose first block is
    /// `s2`.
    /// As a logical-turn index, 3 would name the turn at message 9 and leave
    /// `s2` to `s4` in the request.
    #[test]
    fn prefix_mismatch_position_is_an_array_index() {
        let request = request(tool_use_conversation());

        let error = StreamError::other(
            "api error: invalid_request_error: messages.3.content.0: Invalid `signature` in \
             `thinking` block. The block is bound to a different conversation.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "s2"),
            ("anthropic_thinking_signature", "s3"),
            ("anthropic_thinking_signature", "s4"),
            ("anthropic_thinking_signature", "s5"),
            ("anthropic_thinking_signature", "s6"),
            ("anthropic_thinking_signature", "s7"),
        ]);
    }

    /// With no position, no block is known to be valid, so every thinking block
    /// is stripped in one patch set and the repair takes one round.
    #[test]
    fn prefix_mismatch_without_a_position_strips_every_thinking_block() {
        let request = request(tool_use_conversation());

        let error = StreamError::other(
            "api error: invalid_request_error: Invalid `signature` in `thinking` block. The block \
             is bound to a different conversation.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "s1"),
            ("anthropic_thinking_signature", "s2"),
            ("anthropic_thinking_signature", "s3"),
            ("anthropic_thinking_signature", "s4"),
            ("anthropic_thinking_signature", "s5"),
            ("anthropic_thinking_signature", "s6"),
            ("anthropic_thinking_signature", "s7"),
        ]);
    }

    /// `messages.1.content.1` is a text block, so the position does not
    /// identify a thinking block and is treated as unusable.
    #[test]
    fn prefix_mismatch_naming_a_non_thinking_block_strips_every_thinking_block() {
        let request = request(tool_use_conversation());

        let error = StreamError::other(
            "api error: invalid_request_error: messages.1.content.1: Invalid `signature` in \
             `thinking` block. The block is bound to a different conversation.",
        );

        let patches = patches_for(&request, &error).unwrap();

        assert_eq!(patch_targets(&patches), [
            ("anthropic_thinking_signature", "s1"),
            ("anthropic_thinking_signature", "s2"),
            ("anthropic_thinking_signature", "s3"),
            ("anthropic_thinking_signature", "s4"),
            ("anthropic_thinking_signature", "s5"),
            ("anthropic_thinking_signature", "s6"),
            ("anthropic_thinking_signature", "s7"),
        ]);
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
