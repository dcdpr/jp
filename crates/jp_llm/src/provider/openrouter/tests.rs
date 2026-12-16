use jp_config::providers::llm::LlmProviderConfig;
use jp_conversation::{
    ConversationStream,
    event::{ChatRequest, ChatResponse, ToolCallRequest, ToolCallResponse},
    thread::Thread,
};
use jp_test::{Result, function_name};
use serde_json::json;

use super::{
    messages::convert_events,
    models::{map_model, map_models},
    *,
};
use crate::{
    model::ReasoningDetails,
    query::Truncation,
    tests::test_support::{TestRequest, run_chat_completion},
};

#[path = "test_support.rs"]
pub(crate) mod test_support;

macro_rules! test_all_models {
        ($($fn:ident),* $(,)?) => {
            mod anthropic { use super::*; $(test_all_models!(func; $fn, "openrouter/anthropic/claude-haiku-4.5");)* }
            mod google    { use super::*; $(test_all_models!(func; $fn, "openrouter/google/gemini-2.5-flash");)* }
            mod xai       { use super::*; $(test_all_models!(func; $fn, "openrouter/x-ai/grok-4.3");)* }
            mod minimax   { use super::*; $(test_all_models!(func; $fn, "openrouter/minimax/minimax-m2");)* }
        };
        (func; $fn:ident, $model:literal) => {
            paste::paste! {
                #[test_log::test(tokio::test)]
                async fn [< test_ $fn >]() -> Result {
                    $fn($model, &format!("{}_{}", $model.split('/').nth(1).unwrap(), function_name!())).await
                }
            }
        };
    }

test_all_models![sub_provider_event_metadata];

async fn sub_provider_event_metadata(model: &str, test_name: &str) -> Result {
    let requests = vec![
        TestRequest::chat(ProviderId::Openrouter)
            .model(model.parse().unwrap())
            .enable_reasoning()
            .chat_request("Test message"),
    ];

    run_test(test_name, requests).await?;

    Ok(())
}

/// Records an Opus 5 round trip with parallel tool calls through OpenRouter.
///
/// The follow-up request must preserve `type: "function"` on both calls.
/// Without it, OpenRouter drops the tool results while translating to
/// Anthropic's API and Opus rejects the remaining assistant message as
/// unsupported prefill.
#[test_log::test(tokio::test)]
async fn test_anthropic_opus_5_parallel_tool_round_trip() -> Result {
    let model_id: ModelIdConfig = "openrouter/anthropic/claude-opus-5".parse()?;
    let mut model = ModelDetails::empty(model_id.clone());
    model.context_window = Some(1_000_000);
    model.max_output_tokens = Some(128_000);
    model.reasoning = Some(ReasoningDetails::leveled(
        false, true, true, true, true, true,
    ));
    model.structured_output = Some(true);

    let response_model_id = model_id.clone();
    let response_model = model.clone();
    let requests = vec![
        TestRequest::chat(ProviderId::Openrouter)
            .model(model_id)
            .model_details(model)
            .enable_reasoning()
            .tool_without_parameters("list_items")
            .tool_without_parameters("search_items")
            .chat_request(
                "Call both list_items and search_items in parallel. Do not answer with text \
                 before calling both tools.",
            ),
        TestRequest::func(move |history| {
            let calls: Vec<_> = history
                .iter()
                .filter_map(|event| event.event.as_tool_call_request())
                .collect();
            let mut names: Vec<_> = calls.iter().map(|call| call.name.as_str()).collect();
            names.sort_unstable();
            assert_eq!(names, ["list_items", "search_items"]);

            let mut request = TestRequest::chat(ProviderId::Openrouter)
                .model(response_model_id)
                .model_details(response_model)
                .enable_reasoning();
            for call in calls {
                request = request.event(ToolCallResponse {
                    id: call.id.clone(),
                    result: Ok(format!("{} completed", call.name)),
                });
            }

            Some(request)
        }),
    ];

    run_test(function_name!(), requests).await
}

/// Build a query whose only config is an explicit service tier.
fn tier_query(tier: Option<ServiceTier>) -> ChatQuery {
    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.service_tier = tier;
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

fn request_tier(tier: Option<ServiceTier>) -> Option<serde_json::Value> {
    let model = ModelDetails::empty("openrouter/openai/gpt-5".parse().unwrap());
    let (request, ..) = create_request(&model, tier_query(tier)).unwrap();
    let request = serde_json::to_value(request).unwrap();

    request.get("service_tier").cloned()
}

/// A request naming no tier is never routed to a non-default one, so the field
/// has to be absent rather than spelled out as `default`.
#[test]
fn request_omits_the_tier_when_unset() {
    assert_eq!(request_tier(None), None);
}

#[test]
fn request_omits_the_tier_for_off() {
    // Leaving the field off hands the choice back to OpenRouter's own endpoint
    // ranking, which never reaches a non-default tier unasked.
    assert_eq!(request_tier(Some(ServiceTier::Off)), None);
}

#[test]
fn request_serializes_each_supported_tier() {
    assert_eq!(request_tier(Some(ServiceTier::Flex)), Some(json!("flex")));
    // OpenRouter spells the base rung `default`, not `standard`.
    assert_eq!(
        request_tier(Some(ServiceTier::Standard)),
        Some(json!("default"))
    );
    assert_eq!(
        request_tier(Some(ServiceTier::Priority)),
        Some(json!("priority"))
    );
}

#[test]
fn request_preserves_integer_tool_parameter_type() -> Result {
    let request = TestRequest::chat(ProviderId::Openrouter)
        .tool(
            "fs_read_file",
            json!({
              "type": "object",
              "properties": {
                "start_line": {
                  "type": "integer"
                }
              },
              "required": []
            }),
        )
        .chat_request("Read README.md");
    let TestRequest::Chat { model, query, .. } = request else {
        unreachable!();
    };

    let (request, ..) = create_request(&model, query)?;
    let request = serde_json::to_value(request)?;

    assert_eq!(
        request["tools"][0]["function"],
        serde_json::json!({
            "name": "fs_read_file",
            "strict": true,
            "parameters": {
                "type": "object",
                "properties": {
                    "start_line": {"type": ["integer", "null"]}
                },
                "additionalProperties": false,
                "required": ["start_line"]
            }
        })
    );
    Ok(())
}

/// An object parameter with no declared properties is outside the strict
/// subset, so the tool is sent unstrict and the object stays open.
#[test]
fn request_sends_a_free_form_object_parameter_unstrict() -> Result {
    let request = TestRequest::chat(ProviderId::Openrouter)
        .tool(
            "post",
            json!({
              "type": "object",
              "properties": {
                "url": { "type": "string" },
                "body": { "type": "object" }
              },
              "required": ["url", "body"]
            }),
        )
        .chat_request("Post it");
    let TestRequest::Chat { model, query, .. } = request else {
        unreachable!();
    };

    let (request, ..) = create_request(&model, query)?;
    let request = serde_json::to_value(request)?;

    assert_eq!(
        request["tools"][0]["function"],
        json!({
            "name": "post",
            "parameters": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "body": { "type": "object" }
                },
                "additionalProperties": true,
                "required": ["url", "body"]
            }
        })
    );
    Ok(())
}

/// The `response_format` a request for `schema` sends.
fn response_format_for(schema: serde_json::Value) -> serde_json::Value {
    let request = TestRequest::chat(ProviderId::Openrouter).chat_request(ChatRequest {
        content: "Extract".into(),
        schema: Some(serde_json::from_value(schema).expect("object schema")),
        author: None,
    });
    let TestRequest::Chat { model, query, .. } = request else {
        unreachable!();
    };

    let (request, ..) = create_request(&model, query).expect("request builds");
    serde_json::to_value(request).expect("serializable request")["response_format"].clone()
}

/// Strict mode would reject the free-form `meta` object upstream, or close it.
#[test]
fn structured_output_with_a_free_form_object_is_unstrict() {
    let schema = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "meta": { "type": "object" }
        },
        "required": ["name"]
    });

    assert_eq!(
        response_format_for(schema.clone()),
        json!({
            "type": "json_schema",
            "json_schema": {
                "name": "structured_output",
                "schema": schema,
                "strict": false
            }
        })
    );
}

/// An upstream with OpenAI's strict subset rejects `oneOf` and fails the
/// request, so an overlapping one goes as `anyOf`, with a hint that only one
/// branch may match.
#[test]
fn structured_output_sends_an_overlapping_one_of_as_any_of_with_a_hint() {
    let format = response_format_for(json!({
        "type": "object",
        "properties": {
            "price": { "oneOf": [{ "type": "number" }, { "type": "integer" }] }
        },
        "required": ["price"]
    }));

    assert_eq!(format["json_schema"]["strict"], json!(true));
    assert_eq!(
        format["json_schema"]["schema"]["properties"]["price"],
        json!({
            "anyOf": [{ "type": "number" }, { "type": "integer" }],
            "description": "Exactly one of the `anyOf` alternatives must match."
        })
    );
}

/// The schema takes OpenAI's strict shape, closed objects included, since an
/// OpenAI upstream rejects a strict schema with an open object.
#[test]
fn structured_output_sends_a_disjoint_one_of_as_any_of() {
    let format = response_format_for(json!({
        "type": "object",
        "properties": {
            "price": { "oneOf": [{ "type": "string" }, { "type": "number" }] }
        },
        "required": ["price"]
    }));

    assert_eq!(
        format["json_schema"],
        json!({
            "name": "structured_output",
            "schema": {
                "type": "object",
                "properties": {
                    "price": { "anyOf": [{ "type": "string" }, { "type": "number" }] }
                },
                "required": ["price"],
                "additionalProperties": false
            },
            "strict": true
        })
    );
}

#[test]
fn structured_output_with_a_fixed_shape_is_strict() {
    let format = response_format_for(json!({
        "type": "object",
        "properties": { "name": { "type": "string" } },
        "required": ["name"]
    }));

    assert_eq!(format["json_schema"]["strict"], json!(true));
}

/// A tool-call finish closes the provider stream without ending the Turn.
#[test]
fn tool_call_finish_is_a_clean_completion() -> Result {
    let tool_call: response::Choice = serde_json::from_value(serde_json::json!({
      "finish_reason": null,
      "native_finish_reason": null,
      "delta": {
        "role": "assistant",
        "content": null,
        "reasoning": null,
        "tool_calls": [
          {
            "index": 0,
            "id": "call_1",
            "function": {
              "name": "fs_read_file",
              "arguments": "{\"path\":\"README.md\",\"start_line\":\"1\"}"
            }
          }
        ]
      },
      "error": null
    }))?;
    let finish: response::Choice = serde_json::from_value(serde_json::json!({
      "finish_reason": "tool_calls",
      "native_finish_reason": "tool_calls",
      "delta": {
        "role": null,
        "content": null,
        "reasoning": null,
        "tool_calls": []
      },
      "error": null
    }))?;
    let mut state = AggregationState {
        tool_call_indices: vec![],
        aggregating_reasoning: false,
        aggregating_message: false,
        is_structured: false,
    };

    let events = map_event(tool_call, &mut state)
        .into_iter()
        .chain(map_event(finish, &mut state))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(events, vec![
        Event::tool_call_start(2, "call_1", "fs_read_file"),
        Event::tool_call_args(2, r#"{"path":"README.md","start_line":"1"}"#),
        Event::flush(2),
        Event::Finished(event::FinishReason::Completed),
    ]);
    Ok(())
}

/// A prompt rejected after the response is committed arrives as a 200 stream
/// whose only chunk carries a top-level `error` and an empty `choices` array.
/// The rejection must reach the caller instead of being dropped, which would
/// leave the stream looking merely truncated.
#[test]
fn top_level_error_with_empty_choices_is_reported() -> Result {
    let chunk: OpenRouterChunk = serde_json::from_value(serde_json::json!({
        "id": "gen-1786537769-1XuUJY00pSj6s5GLfq9d",
        "provider": "Azure",
        "choices": [],
        "created": 1_786_537_769,
        "model": "unknown",
        "object": "chat.completion.chunk",
        "system_fingerprint": null,
        "usage": null,
        "error": {
            "code": 400,
            "message": "prompt is too long: 1284668 tokens > 1000000 maximum",
            "metadata": null
        }
    }))?;
    let mut state = AggregationState {
        tool_call_indices: vec![],
        aggregating_reasoning: false,
        aggregating_message: false,
        is_structured: false,
    };

    let events = map_completion(chunk, &mut state);

    let [Err(error)] = events.as_slice() else {
        panic!("expected exactly one error event, got {events:?}");
    };
    assert_eq!(
        error.message(),
        "API error (status 400): prompt is too long: 1284668 tokens > 1000000 maximum"
    );
    // A 400 is the provider rejecting this request as-is. Retrying resends the
    // identical body, so it must not be classified as transient.
    assert_eq!(error.kind, StreamErrorKind::Other);
    assert!(!error.is_retryable());
    Ok(())
}

/// A quota failure delivered as a top-level error is classified by its status
/// code, so the caller can surface the credits hint rather than a bare message.
#[test]
fn top_level_payment_error_is_classified_as_quota() -> Result {
    let chunk: OpenRouterChunk = serde_json::from_value(serde_json::json!({
        "id": "gen-1",
        "provider": "Azure",
        "choices": [],
        "created": 1_786_537_769,
        "model": "unknown",
        "object": "chat.completion.chunk",
        "system_fingerprint": null,
        "usage": null,
        "error": { "code": 402, "message": "Payment required", "metadata": null }
    }))?;
    let mut state = AggregationState {
        tool_call_indices: vec![],
        aggregating_reasoning: false,
        aggregating_message: false,
        is_structured: false,
    };

    let events = map_completion(chunk, &mut state);

    let [Err(error)] = events.as_slice() else {
        panic!("expected exactly one error event, got {events:?}");
    };
    assert_eq!(error.kind, StreamErrorKind::InsufficientQuota);
    Ok(())
}

/// A per-choice error is classified by status code on the same path as a
/// top-level one: a 503 from the upstream provider is worth retrying.
#[test]
fn per_choice_error_is_classified_by_status_code() -> Result {
    let choice: response::Choice = serde_json::from_value(serde_json::json!({
        "finish_reason": "error",
        "native_finish_reason": "error",
        "delta": { "role": null, "content": "", "reasoning": null, "tool_calls": [] },
        "error": { "code": 503, "message": "Provider disconnected unexpectedly", "metadata": null }
    }))?;
    let mut state = AggregationState {
        tool_call_indices: vec![],
        aggregating_reasoning: false,
        aggregating_message: false,
        is_structured: false,
    };

    let events = map_event(choice, &mut state);

    let [Err(error)] = events.as_slice() else {
        panic!("expected exactly one error event, got {events:?}");
    };
    assert_eq!(error.kind, StreamErrorKind::Transient);
    assert!(error.is_retryable());
    Ok(())
}

#[test]
fn an_invalid_model_id_is_an_unknown_model() {
    let error = StreamError::from(jp_openrouter::Error::Api {
        code: 400,
        message: r#"{"error":{"message":"foobarbaz is not a valid model ID","code":400}}"#
            .to_owned(),
    });

    assert_eq!(error.kind, StreamErrorKind::UnknownModel);
    assert!(!error.is_retryable());
}

#[test]
fn a_malformed_request_is_not_an_unknown_model() {
    let error = StreamError::from(jp_openrouter::Error::Api {
        code: 400,
        message: r#"{"error":{"message":"Provider returned error","code":400}}"#.to_owned(),
    });

    assert_eq!(error.kind, StreamErrorKind::Other);
}

fn forced_tool_request(
    reasoning: ReasoningDetails,
    enable_reasoning: bool,
) -> (request::ChatCompletion, Option<ForcedToolFallback>) {
    let request = TestRequest::chat(ProviderId::Openrouter)
        .tool_choice_fn("edit_file")
        .tool_without_parameters("edit_file")
        .chat_request("Edit the file");
    let request = if enable_reasoning {
        request.enable_reasoning()
    } else {
        request
    };
    let TestRequest::Chat {
        mut model, query, ..
    } = request
    else {
        unreachable!();
    };
    model.reasoning = Some(reasoning);

    let (request, _, fallback, _) = create_request(&model, query).unwrap();
    (request, fallback)
}

#[test]
fn forced_tool_with_disableable_reasoning_uses_hard_fallback() {
    let reasoning = ReasoningDetails::leveled(false, true, true, true, true, false);
    let (request, fallback) = forced_tool_request(reasoning, true);
    let fallback = fallback.expect("reasoning with forced tool use needs a fallback");

    assert_eq!(request.tool_choice, Some(tool::ToolChoice::Auto));
    assert_eq!(fallback.strategy, ForceStrategy::DisableThinking);
    assert!(matches!(
        fallback.tool_choice,
        tool::ToolChoice::Function(_)
    ));
    assert!(
        serde_json::to_string(&request.messages)
            .unwrap()
            .contains("MUST call the tool named 'edit_file'")
    );
}

#[test]
fn forced_tool_with_mandatory_reasoning_uses_soft_retries() {
    let reasoning = ReasoningDetails::leveled(false, true, true, true, true, false).always_on();
    let (request, fallback) = forced_tool_request(reasoning, true);
    let fallback = fallback.expect("mandatory reasoning needs a soft fallback");

    assert_eq!(request.tool_choice, Some(tool::ToolChoice::Auto));
    assert_eq!(fallback.strategy, ForceStrategy::EscalatingNudge {
        remaining: SOFT_FORCE_MAX_RETRIES,
    });
}

#[test]
fn forced_tool_without_reasoning_stays_forced() {
    let reasoning = ReasoningDetails::leveled(false, true, true, true, true, false);
    let (request, fallback) = forced_tool_request(reasoning, false);

    assert!(fallback.is_none());
    assert!(matches!(
        request.tool_choice,
        Some(tool::ToolChoice::Function(_))
    ));
}

#[test]
fn hard_fallback_disables_reasoning_and_restores_tool_choice() {
    let reasoning = ReasoningDetails::leveled(false, true, true, true, true, false);
    let (request, fallback) = forced_tool_request(reasoning, true);
    let fallback = fallback.unwrap();
    let request = prepare_force_tool_retry_request(request, vec![], &fallback);

    assert_eq!(
        request.reasoning,
        Some(request::Reasoning {
            exclude: true,
            effort: request::ReasoningEffort::None,
        })
    );
    assert_eq!(request.tool_choice, Some(fallback.tool_choice));
    assert!(
        serde_json::to_string(&request.messages)
            .unwrap()
            .contains("You did not call the required tool")
    );
}

#[test]
fn soft_fallback_decrements_and_stops() {
    let reasoning = ReasoningDetails::leveled(false, true, true, true, true, false).always_on();
    let (request, fallback) = forced_tool_request(reasoning, true);
    let fallback = fallback.unwrap();
    let (request, next) =
        prepare_soft_force_retry_request(request, vec![], &fallback, SOFT_FORCE_MAX_RETRIES);

    assert_eq!(request.tool_choice, Some(tool::ToolChoice::Auto));
    assert_eq!(next.unwrap().strategy, ForceStrategy::EscalatingNudge {
        remaining: SOFT_FORCE_MAX_RETRIES - 1,
    });

    let (_, next) = prepare_soft_force_retry_request(request, vec![], &fallback, 1);
    assert!(next.is_none());
}

#[test]
fn parallel_tool_calls_share_one_assistant_message() -> Result {
    let mut events = ConversationStream::new_test();
    events.start_turn("Inspect the codebase");
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::reasoning(""))
        .add_chat_response(ChatResponse::message("I'll inspect it."))
        .add_tool_call_request(ToolCallRequest::new(
            "call_1".to_owned(),
            "fs_list_files".to_owned(),
            Map::from_iter([("prefixes".to_owned(), serde_json::json!(["crates"]))]),
        ))
        .add_tool_call_request(ToolCallRequest::new(
            "call_2".to_owned(),
            "fs_grep_files".to_owned(),
            Map::from_iter([("pattern".to_owned(), "hook".into())]),
        ))
        .add_tool_call_response(ToolCallResponse {
            id: "call_1".to_owned(),
            result: Ok("files".to_owned()),
        })
        .add_tool_call_response(ToolCallResponse {
            id: "call_2".to_owned(),
            result: Ok("matches".to_owned()),
        })
        .build()?;

    let messages = serde_json::to_value(convert_events(events))?;

    assert_eq!(
        messages,
        serde_json::json!([
            {
                "role": "user",
                "content": [{"type": "text", "text": "Inspect the codebase"}]
            },
            {
                "role": "assistant",
                "content": [{"type": "text", "text": "I'll inspect it."}],
                "tool_calls": [
                    {
                        "id": "call_1",
                        "index": 0,
                        "type": "function",
                        "function": {
                            "name": "fs_list_files",
                            "arguments": "{\"prefixes\":[\"crates\"]}"
                        }
                    },
                    {
                        "id": "call_2",
                        "index": 1,
                        "type": "function",
                        "function": {
                            "name": "fs_grep_files",
                            "arguments": "{\"pattern\":\"hook\"}"
                        }
                    }
                ]
            },
            {
                "role": "tool",
                "content": "files",
                "tool_call_id": "call_1"
            },
            {
                "role": "tool",
                "content": "matches",
                "tool_call_id": "call_2"
            }
        ])
    );
    Ok(())
}

/// Capabilities come from the catalog rather than being left unknown.
/// Leaving them unknown is what made unregistered models silently fall back to
/// provider defaults.
#[test]
fn test_map_model_derives_capabilities() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "anthropic/claude-opus-5-fast",
        "name": "Claude Opus 5 (Fast)",
        "created": 1_784_912_546,
        "context_length": 1_000_000,
        "top_provider": {
            "context_length": 1_000_000,
            "max_completion_tokens": 128_000,
            "is_moderated": true,
        },
        "supported_parameters": [
            "include_reasoning", "max_tokens", "reasoning", "reasoning_effort",
            "response_format", "stop", "structured_outputs", "tool_choice",
            "tools", "verbosity",
        ],
        "reasoning": {
            "mandatory": false,
            "default_enabled": true,
            "supported_efforts": ["max", "xhigh", "high", "medium", "low"],
            "default_effort": "high",
        },
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.context_window, Some(1_000_000));
    assert_eq!(details.max_output_tokens, Some(128_000));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(
            false, true, true, true, true, true
        ))
    );
    assert!(details.supports_disabling_thinking());

    // `created` is when OpenRouter listed the model, not a training cutoff, and
    // this entry reports no cutoff of its own.
    assert_eq!(details.knowledge_cutoff, None);
}

/// A reported cutoff is parsed from its `YYYY-MM-DD` form.
#[test]
fn test_map_model_parses_knowledge_cutoff() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/dated",
        "name": "Dated",
        "created": 1_784_912_546,
        "context_length": 8_192,
        "knowledge_cutoff": "2021-09-30",
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(
        details.knowledge_cutoff,
        chrono::NaiveDate::from_ymd_opt(2021, 9, 30)
    );
}

/// An unparseable cutoff is treated as absent rather than failing the listing.
#[test]
fn test_map_model_ignores_malformed_knowledge_cutoff() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/bad-date",
        "name": "Bad Date",
        "created": 1_784_912_546,
        "context_length": 8_192,
        "knowledge_cutoff": "September 2021",
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.knowledge_cutoff, None);
}

/// `mandatory` reasoning is the one capability any provider reports that maps
/// onto reasoning being impossible to turn off.
#[test]
fn test_map_model_mandatory_reasoning_is_always_on() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/always-thinks",
        "name": "Always Thinks",
        "created": 1_784_912_546,
        "context_length": 200_000,
        "supported_parameters": ["reasoning"],
        "reasoning": {
            "mandatory": true,
            "supported_efforts": ["high", "low"],
        },
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert!(
        !details.supports_disabling_thinking(),
        "mandatory reasoning must not be reported as disableable"
    );
}

/// A model advertising no reasoning parameter at all is recorded as not
/// reasoning, rather than left unknown.
#[test]
fn test_map_model_without_reasoning_is_unsupported() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/plain",
        "name": "Plain",
        "created": 1_784_912_546,
        "context_length": 8_192,
        "supported_parameters": ["max_tokens", "stop"],
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.reasoning, Some(ReasoningDetails::unsupported()));
    assert_eq!(details.structured_output, Some(false));
    assert_eq!(details.max_output_tokens, None);
}

/// The serving provider's context window wins over the model's own, which may
/// be larger than what a request can actually get.
#[test]
fn test_map_model_prefers_serving_provider_context_window() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/routed",
        "name": "Routed",
        "created": 1_784_912_546,
        "context_length": 1_000_000,
        "top_provider": {"context_length": 200_000, "max_completion_tokens": 64_000},
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.context_window, Some(200_000));
    assert_eq!(details.max_output_tokens, Some(64_000));
}

/// A provider that advertises no window of its own falls back to the model's.
#[test]
fn test_map_model_falls_back_to_model_context_window() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/unrouted",
        "name": "Unrouted",
        "created": 1_784_912_546,
        "context_length": 8_192,
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.context_window, Some(8_192));
}

/// A reasoning block naming no efforts describes nothing, so support stays
/// unknown rather than becoming a known ladder with no rungs.
/// Building one would send a `minimal` effort the catalog never announced.
#[test]
fn test_map_model_empty_supported_efforts_stays_unknown() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/undescribed",
        "name": "Undescribed",
        "created": 1_784_912_546,
        "context_length": 200_000,
        "supported_parameters": ["reasoning", "reasoning_effort"],
        "reasoning": {"mandatory": true, "supported_efforts": []},
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.reasoning, None);
    // Unknown support still reads as unable to disable, so nothing is lost by
    // not preserving `mandatory` as a ladder.
    assert!(!details.supports_disabling_thinking());
}

/// A catalog entry that lists no parameters at all reported nothing, which is
/// not the same as the model supporting nothing.
#[test]
fn test_map_model_without_parameters_leaves_support_unknown() {
    let model: response::Model = serde_json::from_value(serde_json::json!({
        "id": "vendor/bare",
        "name": "Bare",
        "created": 1_784_912_546,
        "context_length": 8_192,
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.structured_output, None);
    assert_eq!(details.reasoning, None);
}

#[test]
fn test_map_models_skips_invalid_catalog_entries() {
    let entry = |id: &str| response::Model {
        id: id.to_owned(),
        name: id.to_owned(),
        created: types::response::OffsetDateTimeFmt(chrono::DateTime::UNIX_EPOCH),
        context_length: 128_000,
        top_provider: types::response::TopProvider::default(),
        supported_parameters: vec![],
        reasoning: None,
        knowledge_cutoff: None,
    };

    // An invalid ID in the live Openrouter catalog must not fail the fetch
    // for unrelated models. The `~`-prefixed latest-alias listings are valid
    // and must be kept.
    let models = map_models(vec![
        entry("z-ai/glm-5.2"),
        entry("~anthropic/claude-fable-latest"),
        entry("model with spaces"),
        entry("anthropic/claude-haiku-4.5"),
    ]);

    assert_eq!(
        models
            .iter()
            .map(|m| m.id.name.as_ref())
            .collect::<Vec<_>>(),
        vec![
            "z-ai/glm-5.2",
            "~anthropic/claude-fable-latest",
            "anthropic/claude-haiku-4.5"
        ]
    );
}

/// The metadata map is keyed by the struct's field names, in field order, and
/// carries only the fields that hold a value.
///
/// Pins the exact shape because these keys are a wire contract: they are
/// persisted in conversation event metadata and read back by the provider that
/// owns each one.
#[test]
fn multi_provider_metadata_maps_present_fields_only() {
    let metadata = MultiProviderMetadata {
        openai_encrypted_content: Some("enc".into()),
        anthropic_thinking_signature: None,
        anthropic_redacted_thinking: Some("redacted".into()),
        google_thought_signature: None,
        openrouter_metadata: vec![Map::from_iter([(
            "field".to_owned(),
            "anthropic_redacted_thinking".into(),
        )])],
    };

    let map = Map::from(metadata);

    assert_eq!(
        serde_json::to_string(&map).unwrap(),
        r#"{"openai_encrypted_content":"enc","anthropic_redacted_thinking":"redacted","openrouter_metadata":[{"field":"anthropic_redacted_thinking"}]}"#
    );
}

/// A metadata value the sub-provider did not report is absent from the map, and
/// an empty `openrouter_metadata` list is omitted rather than emitted as `[]`.
#[test]
fn multi_provider_metadata_omits_absent_fields() {
    let map = Map::from(MultiProviderMetadata::default());

    assert_eq!(serde_json::to_string(&map).unwrap(), "{}");
}

async fn run_test(
    test_name: impl AsRef<str>,
    requests: impl IntoIterator<Item = TestRequest>,
) -> Result {
    run_chat_completion(
        test_name,
        ProviderId::Openrouter,
        LlmProviderConfig::default(),
        requests.into_iter().collect(),
    )
    .await
}
