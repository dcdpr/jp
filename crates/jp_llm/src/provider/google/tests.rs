use chrono::NaiveDate;
use jp_config::model::parameters::{
    PartialCustomReasoningConfig, PartialReasoningConfig, ReasoningEffort,
};
use jp_conversation::event::ChatRequest;
use jp_test::function_name;
use serde_json::json;
use test_log::test;

use super::{
    models::{MODEL_OVERRIDES, apply_thinking_support},
    *,
};
use crate::{
    model::{ModelDeprecation, ReasoningDetails},
    query::Truncation,
    tests::test_support::{TestRequest, run_test},
};

#[path = "test_support.rs"]
pub(crate) mod test_support;

// TODO: Test specific conditions as detailed in
// <https://ai.google.dev/gemini-api/docs/thought-signatures>:
//
// - dummy thought signatures
// - multi-turn conversations
#[test(tokio::test)]
async fn test_gemini_3_reasoning() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let request = TestRequest::chat(PROVIDER)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Low),
                exclude: Some(false),
            },
        )))
        .model("google/gemini-3.1-pro-preview".parse().unwrap())
        .event(ChatRequest::from("Test message"));

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// Regression: when reasoning support is unknown (a model newer than this
/// binary) and reasoning is configured, the request must still ask for
/// thoughts.
/// Sending no thinking config lets Gemini think while withholding the thoughts,
/// billing reasoning tokens that never reach the transcript.
#[test]
fn test_unknown_model_requests_thoughts() {
    let model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());
    assert_eq!(model.reasoning, None, "fixture must have unknown reasoning");

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Auto);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("thinking config must be sent for an unknown model");
    assert!(
        thinking.include_thoughts,
        "thoughts must be requested so reasoning reaches the transcript"
    );
}

/// End-to-end: the API's `thinking` flag overrides the table, so a model the
/// API reports as not thinking is never configured for it.
///
/// The fixture must be a model the table *does* carry a ladder for, otherwise
/// the catch-all supplies `None` and the override is never exercised.
#[test]
fn test_map_model_thinking_flag_overrides_table() {
    let model = types::Model {
        base_model_id: "gemini-2.5-flash".to_owned(),
        display_name: "Gemini 2.5 Flash".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: false,
        ..Default::default()
    };

    // The table entry this overrides.
    assert!(
        map_model(types::Model {
            base_model_id: "gemini-2.5-flash".to_owned(),
            thinking: true,
            ..Default::default()
        })
        .reasoning
        .is_some_and(|r| r.is_budgetted()),
        "fixture must target a model the table gives a ladder"
    );

    let details = map_model(model);

    assert_eq!(details.reasoning, Some(ReasoningDetails::unsupported()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
}

#[test]
fn model_override_ids_are_unique() {
    assert_eq!(MODEL_OVERRIDES.duplicate_id(), None);
}

/// An alias takes the catalog's facts but keeps the id and the limits the API
/// reported for it.
#[test]
fn test_map_model_alias_uses_catalog_facts_under_its_own_id() {
    let model = types::Model {
        base_model_id: "gemini-3-flash-preview".to_owned(),
        display_name: "Gemini 3 Flash Preview".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(
        details.id,
        (PROVIDER, "gemini-3-flash-preview").try_into().unwrap()
    );
    assert_eq!(
        details.display_name,
        Some("Gemini 3 Flash Preview".to_owned())
    );
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(true, true, true, true, false, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2025, 1, 1).unwrap())
    );
}

/// A model absent from the catalog keeps the API's limits and nothing else.
#[test]
fn test_map_model_unknown_keeps_only_api_facts() {
    let model = types::Model {
        base_model_id: "gemini-9-unreleased".to_owned(),
        display_name: "Gemini 9".to_owned(),
        input_token_limit: 2_000_000,
        output_token_limit: 100_000,
        thinking: false,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(details, ModelDetails {
        id: (PROVIDER, "gemini-9-unreleased").try_into().unwrap(),
        display_name: Some("Gemini 9".to_owned()),
        context_window: Some(2_000_000),
        max_output_tokens: Some(100_000),
        reasoning: apply_thinking_support(None, false),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    });
}

#[test]
fn test_map_model_gemini_3_8_flash() {
    let model = types::Model {
        base_model_id: "gemini-3.8-flash".to_owned(),
        display_name: "Gemini 3.8 Flash".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(
        details.id,
        (PROVIDER, "gemini-3.8-flash").try_into().unwrap()
    );
    assert_eq!(details.display_name, Some("Gemini 3.8 Flash".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(false, true, true, true, false, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
}

#[test]
fn test_map_model_gemini_4_carbon() {
    let model = types::Model {
        base_model_id: "gemini-4-carbon".to_owned(),
        display_name: "Gemini 4 Carbon".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(
        details.id,
        (PROVIDER, "gemini-4-carbon").try_into().unwrap()
    );
    assert_eq!(details.display_name, Some("Gemini 4 Carbon".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(false, true, true, true, false, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.prefill, None);
}

#[test]
fn test_map_model_gemini_4_argon() {
    let model = types::Model {
        base_model_id: "gemini-4-argon".to_owned(),
        display_name: "Gemini 4 Argon".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(details.id, (PROVIDER, "gemini-4-argon").try_into().unwrap());
    assert_eq!(details.display_name, Some("Gemini 4 Argon".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(false, true, true, true, false, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.prefill, None);
}

#[test]
fn test_map_model_gemini_4_hydrogen() {
    let model = types::Model {
        base_model_id: "gemini-4-hydrogen".to_owned(),
        display_name: "Gemini 4 Hydrogen".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(
        details.id,
        (PROVIDER, "gemini-4-hydrogen").try_into().unwrap()
    );
    assert_eq!(details.display_name, Some("Gemini 4 Hydrogen".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(false, true, true, true, true, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.prefill, None);
}

#[test]
fn test_map_model_gemini_4_neon() {
    let model = types::Model {
        base_model_id: "gemini-4-neon".to_owned(),
        display_name: "Gemini 4 Neon".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(details.id, (PROVIDER, "gemini-4-neon").try_into().unwrap());
    assert_eq!(details.display_name, Some("Gemini 4 Neon".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(false, true, true, true, true, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.prefill, None);
}

#[test]
fn test_map_model_gemini_helium() {
    let model = types::Model {
        base_model_id: "gemini-helium".to_owned(),
        display_name: "Gemini Helium".to_owned(),
        input_token_limit: 1_048_576,
        output_token_limit: 65_536,
        thinking: true,
        ..Default::default()
    };

    let details = map_model(model);

    assert_eq!(details.id, (PROVIDER, "gemini-helium").try_into().unwrap());
    assert_eq!(details.display_name, Some("Gemini Helium".to_owned()));
    assert_eq!(details.context_window, Some(1_048_576));
    assert_eq!(details.max_output_tokens, Some(65_536));
    assert_eq!(
        details.reasoning,
        Some(ReasoningDetails::leveled(true, true, true, true, true, false).always_on())
    );
    assert_eq!(
        details.knowledge_cutoff,
        Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
    );
    assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
    assert_eq!(details.structured_output, Some(true));
    assert_eq!(details.prefill, None);
}

/// Helium rejects `thinking_budget` but accepts `MINIMAL`, so disabling
/// reasoning requests `MINIMAL` with `include_thoughts` set to `false`.
#[test]
fn test_off_on_gemini_helium_requests_minimal_level() {
    let model = table_details((PROVIDER, "gemini-helium").try_into().unwrap());

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("an always-on model still gets a thinking config");

    assert!(!thinking.include_thoughts, "thoughts should be omitted");
    assert_eq!(thinking.thinking_budget, None);
    assert_eq!(thinking.thinking_level, Some(types::ThinkingLevel::Minimal));
}

/// A model whose ladder is unknown still honours the caller's effort.
/// Dropping it would make `-r high` silently do nothing on any thinking model
/// newer than this binary, which is most of Gemini's current catalog.
#[test]
fn test_unknown_thinking_level_honours_requested_effort() {
    assert_eq!(
        effort_to_thinking_level(ReasoningEffort::High, None),
        Some(types::ThinkingLevel::High)
    );
    assert_eq!(
        effort_to_thinking_level(ReasoningEffort::Low, None),
        Some(types::ThinkingLevel::Low)
    );
    assert_eq!(
        effort_to_thinking_level(ReasoningEffort::Medium, None),
        Some(types::ThinkingLevel::Medium)
    );

    assert_eq!(
        effort_to_thinking_level(ReasoningEffort::XHigh, None),
        Some(types::ThinkingLevel::XHigh)
    );

    // `Max` maps to `XHigh`, Gemini's highest thinking level.
    assert_eq!(
        effort_to_thinking_level(ReasoningEffort::Max, None),
        Some(types::ThinkingLevel::XHigh)
    );

    // `auto` leaves the choice to the model.
    assert_eq!(effort_to_thinking_level(ReasoningEffort::Auto, None), None);
}

/// A model absent from the catalog has no known reasoning levels, so `XHigh` is
/// passed through as `ThinkingLevel::XHigh` rather than clamped to `High`.
#[test]
fn test_xhigh_on_unknown_model_requests_xhigh() {
    let model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());
    assert_eq!(model.reasoning, None, "fixture must have unknown reasoning");

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::XHigh),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("configured reasoning sends a thinking config");

    assert_eq!(thinking.thinking_level, Some(types::ThinkingLevel::XHigh));
}

/// An explicit `off` on a model whose support is unknown sends the documented
/// disable rather than nothing.
///
/// Sending nothing takes a provider default that, on a modern model, thinks and
/// bills for reasoning the caller turned off.
/// A custom `base_url` may also serve a model that accepts the disable, so the
/// endpoint is the judge.
#[test]
fn test_off_on_unknown_model_attempts_disable() {
    let model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());
    assert_eq!(model.reasoning, None, "fixture must be unknown");

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("an explicit off must not be silently dropped");

    assert!(!thinking.include_thoughts);
    assert_eq!(thinking.thinking_budget, Some(0));
}

/// A leveled model that cannot turn reasoning off must not be sent
/// `thinking_budget: 0` when reasoning is off: that both disables a model which
/// rejects being disabled and uses the budget form for a level-based model.
/// Its lowest supported level is requested with the thoughts withheld instead.
#[test]
fn test_off_on_always_on_leveled_model_uses_lowest_level() {
    let mut model = ModelDetails::empty((PROVIDER, "gemini-3.1-pro-preview").try_into().unwrap());
    model.max_output_tokens = Some(65_536);
    // Mirrors the table entry: low and high only, reasoning always on.
    model.reasoning =
        Some(ReasoningDetails::leveled(false, true, false, true, false, false).always_on());

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Off);
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("an always-on model still gets a thinking config");

    assert!(!thinking.include_thoughts, "thoughts are withheld");
    assert_eq!(
        thinking.thinking_budget, None,
        "a level-based model takes no token budget"
    );
    assert_eq!(thinking.thinking_level, Some(types::ThinkingLevel::Low));
}

/// An absolute reasoning effort resolves against the request's output limit,
/// not the model's capacity. 12,000 tokens is `high` of a configured
/// 16,000-token limit, but only `low` of the model's 65,536.
#[test]
fn test_absolute_effort_resolves_against_configured_max_tokens() {
    let mut model = ModelDetails::empty((PROVIDER, "gemini-3.8-flash").try_into().unwrap());
    model.max_output_tokens = Some(65_536);
    // Mirrors the table entry: low through high, reasoning always on.
    model.reasoning =
        Some(ReasoningDetails::leveled(false, true, true, true, false, false).always_on());

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.max_tokens = Some(16_000);
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::Absolute(12_000.into())),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("configured reasoning sends a thinking config");

    assert_eq!(thinking.thinking_level, Some(types::ThinkingLevel::High));
}

#[test]
fn test_xhigh_effort_requests_xhigh_level_when_supported() {
    let model = table_details((PROVIDER, "gemini-4-hydrogen").try_into().unwrap());

    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(PartialReasoningConfig::Custom(
        PartialCustomReasoningConfig {
            effort: Some(ReasoningEffort::XHigh),
            exclude: Some(false),
        },
    ));
    events.add_config_delta(delta);

    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    let thinking = request
        .generation_config
        .and_then(|c| c.thinking_config)
        .expect("configured reasoning sends a thinking config");

    assert_eq!(thinking.thinking_level, Some(types::ThinkingLevel::XHigh));
    assert_eq!(
        thinking.thinking_budget, None,
        "a level-based model takes no token budget"
    );
}

/// Gemini's API expects `"XHIGH"` without an underscore, not the `"X_HIGH"`
/// that a `SCREAMING_SNAKE_CASE` serde rename of `XHigh` would produce.
///
/// See:
/// <https://aistudio.google.com/api-reference/generate-content/generate-content#request-body>
#[test]
fn test_xhigh_level_wire_spelling() {
    assert_eq!(
        serde_json::to_value(types::ThinkingLevel::XHigh).unwrap(),
        Value::from("XHIGH")
    );
}

/// A model the API reports as not thinking is recorded as not reasoning, even
/// when the built-in table claims a ladder for it.
/// Sending a thinking budget to such a model configures a mode it does not
/// have.
#[test]
fn test_apply_thinking_support_overrides_table() {
    let table = Some(ReasoningDetails::budgetted(0, Some(24_576)));

    assert_eq!(
        apply_thinking_support(table, false),
        Some(ReasoningDetails::unsupported())
    );
}

/// A thinking model keeps whatever the table says, including "unknown", since
/// the API reports no effort levels to derive a ladder from.
#[test]
fn test_apply_thinking_support_keeps_table_when_thinking() {
    let table = Some(ReasoningDetails::leveled(
        false, true, true, true, false, false,
    ));

    assert_eq!(apply_thinking_support(table, true), table);
    assert_eq!(apply_thinking_support(None, true), None);
}

/// The role and text of every part in `contents`, in order.
///
/// Non-text parts are reported as `None`.
fn content_texts(contents: &[types::Content]) -> Vec<(Option<types::Role>, Vec<Option<String>>)> {
    contents
        .iter()
        .map(|content| {
            let texts = content
                .parts
                .iter()
                .map(|part| match &part.data {
                    types::ContentData::Text(text) => Some(text.clone()),
                    _ => None,
                })
                .collect();

            (content.role, texts)
        })
        .collect()
}

/// A conversation ending in partial assistant output, as a retry or an
/// interrupt commits it.
fn partial_response_query() -> ChatQuery {
    let mut events = ConversationStream::new_test();
    events.start_turn(ChatRequest::from("Tell me about X"));
    events
        .current_turn_mut()
        .add_chat_response(ChatResponse::reasoning("Thinking about X"))
        .add_chat_response(ChatResponse::message("X is a topic that was first"))
        .build()
        .unwrap();

    ChatQuery {
        thread: jp_conversation::thread::Thread {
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

/// Gemini rejects a request ending with a model turn ("Requests ending with a
/// model turn are not supported."), which is the shape a retry produces after
/// committing partial output.
/// A model with unknown prefill support gets the synthetic continue message, so
/// the request ends with a user turn.
#[test]
fn test_continue_appended_when_request_ends_with_model_turn() {
    let model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());
    assert_eq!(model.prefill, None, "fixture must have unknown prefill");

    let (request, _) = create_request(&model, partial_response_query()).unwrap();

    assert_eq!(content_texts(&request.contents), vec![
        (Some(types::Role::User), vec![Some(
            "Tell me about X".to_owned()
        )]),
        (Some(types::Role::Model), vec![
            Some("Thinking about X".to_owned()),
            Some("X is a topic that was first".to_owned()),
        ]),
        (Some(types::Role::User), vec![Some(
            "Continue your response exactly from where you left off. Do not repeat content you \
             already produced."
                .to_owned()
        )]),
    ]);
}

/// A model known to accept prefill continues from its own trailing turn, so no
/// message is added.
#[test]
fn test_trailing_model_turn_kept_when_prefill_supported() {
    let mut model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());
    model.prefill = Some(true);

    let (request, _) = create_request(&model, partial_response_query()).unwrap();

    assert_eq!(content_texts(&request.contents), vec![
        (Some(types::Role::User), vec![Some(
            "Tell me about X".to_owned()
        )]),
        (Some(types::Role::Model), vec![
            Some("Thinking about X".to_owned()),
            Some("X is a topic that was first".to_owned()),
        ]),
    ]);
}

/// A request already ending with a user turn is sent unchanged.
#[test]
fn test_no_continue_when_request_ends_with_user_turn() {
    let model = ModelDetails::empty((PROVIDER, "gemini-future-99").try_into().unwrap());

    let mut events = ConversationStream::new_test();
    events.start_turn(ChatRequest::from("Tell me about X"));
    let query = ChatQuery {
        thread: jp_conversation::thread::Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, _) = create_request(&model, query).unwrap();

    assert_eq!(content_texts(&request.contents), vec![(
        Some(types::Role::User),
        vec![Some("Tell me about X".to_owned())]
    )]);
}

/// Records a live request for a Gemini model absent from the built-in table,
/// with an explicit effort.
///
/// Validates the inference the unit tests cannot: that a model newer than this
/// binary accepts a `thinking_level`, rather than the token-budget form 2.x
/// models take.
/// Most of Gemini's current catalog reaches this path.
#[test(tokio::test)]
async fn test_unknown_model_inferred_thinking_level()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let id: ModelIdConfig = "google/gemini-3.5-flash".parse().unwrap();

    // Mirrors what `map_model` derives: limits from the API, and no reasoning
    // ladder because the model is absent from the table.
    let mut details = ModelDetails::empty(id.clone());
    details.context_window = Some(1_048_576);
    details.max_output_tokens = Some(65_536);
    assert_eq!(details.reasoning, None, "fixture must be unknown");

    let request = TestRequest::chat(PROVIDER)
        .model(id)
        .model_details(details)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::High),
                exclude: Some(false),
            },
        )))
        .event(ChatRequest::from("What is 2 + 2?"));

    run_test(PROVIDER, function_name!(), Some(request)).await
}

#[test(tokio::test)]
async fn test_gemini_4_hydrogen_xhigh_reasoning()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let id: ModelIdConfig = "google/gemini-4-hydrogen".parse().unwrap();

    // Combine the catalog entry with the token limits `map_model` reads from
    // the API.
    let mut details = table_details(id.clone());
    details.context_window = Some(1_048_576);
    details.max_output_tokens = Some(65_536);

    let request = TestRequest::chat(PROVIDER)
        .model(id)
        .model_details(details)
        .reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::XHigh),
                exclude: Some(false),
            },
        )))
        .event(ChatRequest::from(
            "A bat and a ball cost $1.10 in total. The bat costs $1.00 more than the ball. How \
             much does the ball cost? Answer in one sentence.",
        ));

    run_test(PROVIDER, function_name!(), Some(request)).await
}

/// The Gemini client deserializes a function call without `args` as
/// `Value::Null`; `map_candidate` normalizes it to `"{}"` so `EventBuilder`
/// accepts it as an empty argument object.
#[test]
fn a_function_call_without_args_streams_an_empty_object() {
    let response: types::GenerateContentResponse = serde_json::from_value(json!({
        "candidates": [{
            "content": {
                "parts": [{ "functionCall": { "name": "git_status" } }],
                "role": "model",
            },
            "finishReason": "STOP",
            "index": 0,
        }],
        "usageMetadata": {
            "promptTokenCount": 10,
            "totalTokenCount": 20,
            "promptTokensDetails": [],
            "cacheTokensDetails": [],
            "candidatesTokensDetails": [],
            "toolUsePromptTokensDetails": [],
        },
    }))
    .expect("valid response chunk");

    let events = map_response(response, &mut IndexMap::new(), false).expect("mappable chunk");

    assert_eq!(events, vec![
        Event::tool_call_start(0, "git_status_0", "git_status"),
        Event::tool_call_args(0, "{}"),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]);
}

/// Gemini can end a response with a part holding no text and only a thought
/// signature.
/// The signature is part of the model's turn and has to reach the next request.
mod trailing_thought_signature {
    use gemini_client_rs::types;
    use indexmap::IndexMap;
    use jp_conversation::{
        ConversationEvent, ConversationStream,
        event::{ChatRequest, ToolCallRequest, ToolCallResponse},
    };
    use serde_json::{Map, Value, json};

    use crate::{
        event::Event,
        event_builder::EventBuilder,
        provider::google::{
            THOUGHT_SIGNATURE_DUMMY_VALUE, THOUGHT_SIGNATURE_KEY, convert_events, map_response,
        },
    };

    fn chunk(parts: &Value, finish_reason: Option<&str>) -> types::GenerateContentResponse {
        serde_json::from_value(json!({
            "candidates": [{
                "content": { "parts": parts, "role": "model" },
                "finishReason": finish_reason,
                "index": 0,
            }],
            "usageMetadata": {
                "promptTokenCount": 10,
                "totalTokenCount": 20,
                "promptTokensDetails": [],
                "cacheTokensDetails": [],
                "candidatesTokensDetails": [],
                "toolUsePromptTokensDetails": [],
            },
        }))
        .expect("valid response chunk")
    }

    /// Map the chunks the way a live stream does, and commit the events the way
    /// the turn coordinator does.
    fn commit(chunks: Vec<types::GenerateContentResponse>) -> Vec<ConversationEvent> {
        let mut state = IndexMap::new();
        let mut builder = EventBuilder::new();
        let mut committed = vec![];

        for chunk in chunks {
            for event in map_response(chunk, &mut state, false).expect("mappable chunk") {
                match event {
                    Event::Part {
                        index,
                        part,
                        metadata,
                    } => builder.handle_part(index, part, metadata),
                    Event::Flush { index, metadata } => {
                        committed.extend(builder.handle_flush(index, metadata).unwrap());
                    }
                    Event::Finished(_) => committed.extend(builder.drain()),
                    _ => {}
                }
            }
        }

        committed
    }

    fn signatures(events: &[ConversationEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| e.metadata.get(THOUGHT_SIGNATURE_KEY))
            .filter_map(Value::as_str)
            .collect()
    }

    /// The shape Gemini sent when it stopped without answering: reasoning, a
    /// message holding only a newline, then the signature on an empty part.
    #[test]
    fn signature_after_a_blank_message_is_kept_and_resent() {
        let committed = commit(vec![
            chunk(
                &json!([{ "thought": true, "text": "Refining the plan." }]),
                None,
            ),
            chunk(&json!([{ "text": "\n" }]), None),
            chunk(
                &json!([{ "text": "", "thoughtSignature": "SIG" }]),
                Some("STOP"),
            ),
        ]);

        assert_eq!(signatures(&committed), ["SIG"]);

        let mut events = ConversationStream::new_test();
        events.start_turn(ChatRequest::from("plan it"));
        events.extend(committed);
        events.start_turn(ChatRequest::from("continue"));

        let contents = convert_events(events);
        let model = &contents[1];
        assert_eq!(model.role, Some(types::Role::Model));

        // Resent as Google sent it: a non-thought part with no text.
        let last = model.parts.last().expect("model parts");
        assert!(!last.thought);
        assert!(matches!(&last.data, types::ContentData::Text(text) if text.is_empty()));
        assert_eq!(last.thought_signature.as_deref(), Some("SIG"));
    }

    /// A non-thought signed part directly after reasoning keeps its own part:
    /// moving the signature onto the thought part would cross the boundary
    /// Google drew between them.
    #[test]
    fn signature_after_reasoning_keeps_its_non_thought_part() {
        let committed = commit(vec![
            chunk(
                &json!([{ "thought": true, "text": "Refining the plan." }]),
                None,
            ),
            chunk(
                &json!([{ "text": "", "thoughtSignature": "SIG" }]),
                Some("STOP"),
            ),
        ]);

        let mut events = ConversationStream::new_test();
        events.start_turn(ChatRequest::from("plan it"));
        events.extend(committed);
        events.start_turn(ChatRequest::from("continue"));

        let contents = convert_events(events);
        let model = &contents[1];
        assert_eq!(model.role, Some(types::Role::Model));
        assert_eq!(model.parts.len(), 2);

        let reasoning = &model.parts[0];
        assert!(reasoning.thought);
        assert!(
            matches!(&reasoning.data, types::ContentData::Text(text) if text == "Refining the plan.")
        );
        assert_eq!(reasoning.thought_signature, None);

        let signed = &model.parts[1];
        assert!(!signed.thought);
        assert!(matches!(&signed.data, types::ContentData::Text(text) if text.is_empty()));
        assert_eq!(signed.thought_signature.as_deref(), Some("SIG"));
    }

    /// An empty thought part ends the reasoning it streams in, so its signature
    /// joins that reasoning, the way it would arrive unstreamed.
    #[test]
    fn thought_signature_after_reasoning_joins_the_reasoning() {
        let committed = commit(vec![
            chunk(
                &json!([{ "thought": true, "text": "Refining the plan." }]),
                None,
            ),
            chunk(
                &json!([{ "thought": true, "text": "", "thoughtSignature": "SIG" }]),
                Some("STOP"),
            ),
        ]);

        let mut events = ConversationStream::new_test();
        events.start_turn(ChatRequest::from("plan it"));
        events.extend(committed);
        events.start_turn(ChatRequest::from("continue"));

        let contents = convert_events(events);
        let model = &contents[1];
        assert_eq!(model.parts.len(), 1);

        let reasoning = &model.parts[0];
        assert!(reasoning.thought);
        assert!(
            matches!(&reasoning.data, types::ContentData::Text(text) if text == "Refining the plan.")
        );
        assert_eq!(reasoning.thought_signature.as_deref(), Some("SIG"));
    }

    /// A signature arriving while an answer is still open belongs to that
    /// answer; it does not become an event of its own.
    #[test]
    fn signature_after_an_answer_attaches_to_the_answer() {
        let committed = commit(vec![
            chunk(
                &json!([{ "thought": true, "text": "Refining the plan." }]),
                None,
            ),
            chunk(&json!([{ "text": "Here is the plan." }]), None),
            chunk(
                &json!([{ "text": "", "thoughtSignature": "SIG" }]),
                Some("STOP"),
            ),
        ]);

        assert_eq!(committed.len(), 2);
        let answer = committed[1]
            .as_chat_response()
            .and_then(|r| r.as_message())
            .expect("answer message");
        assert_eq!(answer, "Here is the plan.");
        assert_eq!(
            committed[1].metadata.get(THOUGHT_SIGNATURE_KEY),
            Some(&json!("SIG"))
        );
    }

    /// Gemini signs only the first parallel function call in a step, and
    /// expects the history back in that shape: the signature on the first call,
    /// no signature on subsequent calls, and a response for each call.
    ///
    /// See: <https://ai.google.dev/gemini-api/docs/thought-signatures>
    #[test]
    fn parallel_function_calls_resend_the_signature_on_the_first_call_only() {
        let committed = commit(vec![chunk(
            &json!([
                {
                    "functionCall": { "id": "call_paris", "name": "weather", "args": { "city": "Paris" } },
                    "thoughtSignature": "SIG",
                },
                {
                    "functionCall": { "id": "call_london", "name": "weather", "args": { "city": "London" } },
                },
            ]),
            Some("STOP"),
        )]);

        assert_eq!(committed.len(), 2);
        assert_eq!(signatures(&committed), ["SIG"]);
        assert_eq!(
            committed[0].as_tool_call_request().map(|r| r.id.as_str()),
            Some("call_paris")
        );

        let mut events = ConversationStream::new_test();
        events.start_turn(ChatRequest::from("Weather in Paris and London?"));
        events.extend(committed);
        events.extend([
            ConversationEvent::now(ToolCallResponse {
                id: "call_paris".to_owned(),
                result: Ok("15C".to_owned()),
            }),
            ConversationEvent::now(ToolCallResponse {
                id: "call_london".to_owned(),
                result: Ok("12C".to_owned()),
            }),
        ]);

        let contents = convert_events(events);
        assert_eq!(contents.len(), 3);

        let model = &contents[1];
        assert_eq!(model.role, Some(types::Role::Model));
        let calls: Vec<_> = model
            .parts
            .iter()
            .map(|part| match &part.data {
                types::ContentData::FunctionCall(call) => {
                    (call.id.as_deref(), part.thought_signature.as_deref())
                }
                other => panic!("expected a function call, got {other:?}"),
            })
            .collect();
        assert_eq!(calls, [
            (Some("call_paris"), Some("SIG")),
            (Some("call_london"), None),
        ]);

        let user = &contents[2];
        assert_eq!(user.role, Some(types::Role::User));
        let responses: Vec<_> = user
            .parts
            .iter()
            .map(|part| match &part.data {
                types::ContentData::FunctionResponse(response) => response.id.as_deref(),
                other => panic!("expected a function response, got {other:?}"),
            })
            .collect();
        assert_eq!(responses, [Some("call_paris"), Some("call_london")]);
    }

    /// When a step's first function call has no signature (such as history from
    /// another model), it receives the dummy signature that skips validation;
    /// subsequent calls receive none.
    /// Gemini validates every step of the current turn, so each parallel batch
    /// gets its own dummy.
    #[test]
    fn unsigned_parallel_function_calls_get_the_dummy_on_the_first_call_of_each_step() {
        let mut events = ConversationStream::new_test();
        events.start_turn(ChatRequest::from(
            "Weather in Paris, London, Berlin and Rome?",
        ));
        events.extend([
            ConversationEvent::now(ToolCallRequest::new(
                "call_paris".to_owned(),
                "weather".to_owned(),
                Map::from_iter([("city".to_owned(), json!("Paris"))]),
            )),
            ConversationEvent::now(ToolCallRequest::new(
                "call_london".to_owned(),
                "weather".to_owned(),
                Map::from_iter([("city".to_owned(), json!("London"))]),
            )),
            ConversationEvent::now(ToolCallResponse {
                id: "call_paris".to_owned(),
                result: Ok("15C".to_owned()),
            }),
            ConversationEvent::now(ToolCallResponse {
                id: "call_london".to_owned(),
                result: Ok("12C".to_owned()),
            }),
            ConversationEvent::now(ToolCallRequest::new(
                "call_berlin".to_owned(),
                "weather".to_owned(),
                Map::from_iter([("city".to_owned(), json!("Berlin"))]),
            )),
            ConversationEvent::now(ToolCallRequest::new(
                "call_rome".to_owned(),
                "weather".to_owned(),
                Map::from_iter([("city".to_owned(), json!("Rome"))]),
            )),
        ]);

        let contents = convert_events(events);
        assert_eq!(contents.len(), 4);

        let first_step: Vec<_> = contents[1]
            .parts
            .iter()
            .map(|part| part.thought_signature.as_deref())
            .collect();
        assert_eq!(first_step, [Some(THOUGHT_SIGNATURE_DUMMY_VALUE), None]);

        let second_step: Vec<_> = contents[3]
            .parts
            .iter()
            .map(|part| part.thought_signature.as_deref())
            .collect();
        assert_eq!(second_step, [Some(THOUGHT_SIGNATURE_DUMMY_VALUE), None]);
    }

    /// Empty parts without a signature carry nothing and stay skipped.
    #[test]
    fn empty_part_without_signature_commits_nothing() {
        let committed = commit(vec![
            chunk(&json!([{ "text": "Here is the plan." }]), None),
            chunk(&json!([{ "text": "" }]), Some("STOP")),
        ]);

        assert_eq!(committed.len(), 1);
        assert_eq!(signatures(&committed), [] as [&str; 0]);
    }
}

mod thought_signature_recovery {
    use gemini_client_rs::types;

    use crate::{
        error::StreamError,
        event::{EventMatcher, PatchAction},
        provider::google::{
            THOUGHT_SIGNATURE_DUMMY_VALUE, THOUGHT_SIGNATURE_KEY, build_thought_signature_patch,
            is_corrupted_thought_signature,
        },
    };

    fn text_part(text: &str) -> types::ContentPart {
        types::ContentPart {
            data: types::ContentData::Text(text.to_owned()),
            thought: false,
            thought_signature: None,
            metadata: None,
        }
    }

    fn thought_part(text: &str, sig: &str) -> types::ContentPart {
        types::ContentPart {
            data: types::ContentData::Text(text.to_owned()),
            thought: true,
            thought_signature: Some(sig.to_owned()),
            metadata: None,
        }
    }

    fn function_call_part(name: &str, sig: &str) -> types::ContentPart {
        types::ContentPart {
            data: types::ContentData::FunctionCall(types::FunctionCall {
                name: name.to_owned(),
                id: None,
                arguments: serde_json::Value::Null,
            }),
            thought: false,
            thought_signature: Some(sig.to_owned()),
            metadata: None,
        }
    }

    fn function_response_part(name: &str) -> types::ContentPart {
        types::ContentPart {
            data: types::ContentData::FunctionResponse(types::FunctionResponse {
                name: name.to_owned(),
                id: None,
                response: types::FunctionResponsePayload {
                    content: serde_json::Value::String("ok".to_owned()),
                },
            }),
            thought: false,
            thought_signature: None,
            metadata: None,
        }
    }

    fn content(role: types::Role, parts: Vec<types::ContentPart>) -> types::Content {
        types::Content {
            role: Some(role),
            parts,
        }
    }

    fn request(contents: Vec<types::Content>) -> types::GenerateContentRequest {
        types::GenerateContentRequest {
            system_instruction: None,
            contents,
            tools: vec![],
            tool_config: None,
            generation_config: None,
            service_tier: None,
        }
    }

    #[test]
    fn detects_corrupted_signature_error() {
        let err = StreamError::other(
            "API Error: \
             {\"status\":400,\"message\":{\"error\":{\"code\":400,\"message\":\"Corrupted thought \
             signature.\",\"status\":\"INVALID_ARGUMENT\"}},\"context\":{\"cause\":\"Invalid \
             status code\"}}",
        );
        assert!(is_corrupted_thought_signature(&err));
    }

    #[test]
    fn ignores_unrelated_errors() {
        let err = StreamError::other("API Error: rate limit exceeded");
        assert!(!is_corrupted_thought_signature(&err));
    }

    #[test]
    fn ignores_retryable_errors() {
        let err = StreamError::transient("Corrupted thought signature.");
        assert!(!is_corrupted_thought_signature(&err));
    }

    /// Google validates thought signatures only within the current turn, so an
    /// earlier turn's signature is never the one it rejected and stripping it
    /// would leave the next request failing identically.
    #[test]
    fn builds_patch_for_signature_in_the_current_turn() {
        let req = request(vec![
            content(types::Role::User, vec![text_part("hello")]),
            content(types::Role::Model, vec![
                thought_part("thinking 1", "sig_previous_turn"),
                text_part("response 1"),
            ]),
            content(types::Role::User, vec![text_part("follow up")]),
            content(types::Role::Model, vec![
                thought_part("thinking 2", "sig_current_turn"),
                text_part("response 2"),
            ]),
        ]);

        let patches = build_thought_signature_patch(&req).unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
            key: THOUGHT_SIGNATURE_KEY.to_owned(),
            value: "sig_current_turn".to_owned(),
        });
        assert_eq!(
            patches[0].action,
            PatchAction::RemoveMetadata(THOUGHT_SIGNATURE_KEY.to_owned())
        );
    }

    /// Nothing in the current turn can be stripped to fix the request, so the
    /// error is reported rather than answered with a patch that cannot help.
    #[test]
    fn returns_none_when_only_earlier_turns_are_signed() {
        let req = request(vec![
            content(types::Role::User, vec![text_part("hello")]),
            content(types::Role::Model, vec![thought_part(
                "thinking",
                "sig_previous_turn",
            )]),
            content(types::Role::User, vec![text_part("follow up")]),
            content(types::Role::Model, vec![text_part("unsigned answer")]),
        ]);

        assert!(build_thought_signature_patch(&req).is_none());
    }

    /// A turn spans every step of a tool-use loop: the function responses
    /// inside it are user messages, but they do not begin a new turn, so
    /// signatures from earlier steps stay in scope.
    #[test]
    fn function_responses_do_not_start_a_new_turn() {
        let req = request(vec![
            content(types::Role::User, vec![text_part("first prompt")]),
            content(types::Role::Model, vec![function_call_part(
                "old_tool",
                "sig_previous_turn",
            )]),
            content(types::Role::User, vec![function_response_part("old_tool")]),
            content(types::Role::Model, vec![text_part("answer")]),
            content(types::Role::User, vec![text_part("second prompt")]),
            content(types::Role::Model, vec![function_call_part(
                "step_one",
                "sig_step_one",
            )]),
            content(types::Role::User, vec![function_response_part("step_one")]),
            content(types::Role::Model, vec![function_call_part(
                "step_two",
                "sig_step_two",
            )]),
        ]);

        let patches = build_thought_signature_patch(&req).unwrap();
        assert_eq!(patches[0].matcher, EventMatcher::MetadataValue {
            key: THOUGHT_SIGNATURE_KEY.to_owned(),
            value: "sig_step_one".to_owned(),
        });
    }

    #[test]
    fn skips_dummy_signatures() {
        let req = request(vec![content(types::Role::Model, vec![
            types::ContentPart {
                data: types::ContentData::Text("text".to_owned()),
                thought: false,
                thought_signature: Some(THOUGHT_SIGNATURE_DUMMY_VALUE.to_owned()),
                metadata: None,
            },
        ])]);

        assert!(build_thought_signature_patch(&req).is_none());
    }

    #[test]
    fn returns_none_without_signatures() {
        let req = request(vec![
            content(types::Role::User, vec![text_part("hello")]),
            content(types::Role::Model, vec![text_part("world")]),
        ]);

        assert!(build_thought_signature_patch(&req).is_none());
    }

    #[test]
    fn returns_none_for_empty_request() {
        let req = request(vec![]);
        assert!(build_thought_signature_patch(&req).is_none());
    }
}

mod transform_schema {
    use serde_json::{Map, Value, json};

    use super::transform_schema;

    #[expect(clippy::needless_pass_by_value)]
    fn schema(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn const_rewritten_to_enum() {
        let input = schema(json!({
          "type": "string",
          "const": "tool_call.my_tool.call_123"
        }));

        let out = transform_schema(input);

        assert_eq!(out.get("const"), None);
        assert_eq!(out["enum"], json!(["tool_call.my_tool.call_123"]));
        assert_eq!(out["type"], "string");
    }

    #[test]
    fn const_rewritten_for_non_string_values() {
        let input = schema(json!({
          "type": "integer",
          "const": 42
        }));

        let out = transform_schema(input);

        assert_eq!(out.get("const"), None);
        assert_eq!(out["enum"], json!([42]));
    }

    #[test]
    fn nested_const_in_properties_rewritten() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "inquiry_id": {
              "type": "string",
              "const": "tool_call.fs_modify_file.call_abc"
            },
            "answer": {
              "type": "boolean"
            }
          },
          "required": [
            "inquiry_id",
            "answer"
          ]
        }));

        let out = transform_schema(input);

        let inquiry_id = out["properties"]["inquiry_id"].as_object().unwrap();
        assert_eq!(inquiry_id.get("const"), None);
        assert_eq!(
            inquiry_id["enum"],
            json!(["tool_call.fs_modify_file.call_abc"])
        );
        assert_eq!(inquiry_id["type"], "string");
        assert_eq!(out["properties"]["answer"]["type"], "boolean");
    }

    #[test]
    fn deeply_nested_const_rewritten() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "outer": {
              "type": "object",
              "properties": {
                "inner": {
                  "type": "string",
                  "const": "fixed"
                }
              }
            }
          }
        }));

        let out = transform_schema(input);

        let inner = &out["properties"]["outer"]["properties"]["inner"];
        assert_eq!(inner.get("const"), None);
        assert_eq!(inner["enum"], json!(["fixed"]));
    }

    #[test]
    fn const_in_array_items_rewritten() {
        let input = schema(json!({
          "type": "array",
          "items": {
            "type": "string",
            "const": "only_value"
          }
        }));

        let out = transform_schema(input);

        let items = out["items"].as_object().unwrap();
        assert_eq!(items.get("const"), None);
        assert_eq!(items["enum"], json!(["only_value"]));
    }

    #[test]
    fn ref_inlined_from_defs() {
        let input = schema(json!({
          "type": "array",
          "items": {
            "$ref": "#/$defs/CountryInfo"
          },
          "$defs": {
            "CountryInfo": {
              "type": "object",
              "properties": {
                "continent": {
                  "type": "string"
                },
                "gdp": {
                  "type": "integer"
                }
              },
              "required": [
                "continent",
                "gdp"
              ]
            }
          }
        }));

        let out = transform_schema(input);

        // $defs should be removed from the output.
        assert!(out.get("$defs").is_none());

        // items should be the inlined definition.
        let items = out["items"].as_object().unwrap();
        assert_eq!(items["type"], "object");
        assert_eq!(items["properties"]["continent"]["type"], "string");
        assert_eq!(items["properties"]["gdp"]["type"], "integer");
        assert_eq!(items["required"], json!(["continent", "gdp"]));
    }

    #[test]
    fn ref_with_sibling_fields_preserved() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "person": {
              "$ref": "#/$defs/Person",
              "description": "The main person"
            }
          },
          "$defs": {
            "Person": {
              "type": "object",
              "properties": {
                "name": {
                  "type": "string"
                }
              }
            }
          }
        }));

        let out = transform_schema(input);

        // Sibling "description" should be preserved alongside inlined def.
        let person = out["properties"]["person"].as_object().unwrap();
        assert_eq!(person["type"], "object");
        assert_eq!(person["description"], "The main person");
        assert_eq!(person["properties"]["name"]["type"], "string");
    }

    #[test]
    fn ref_in_nested_property() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "addr": {
              "$ref": "#/$defs/Address"
            }
          },
          "$defs": {
            "Address": {
              "type": "object",
              "properties": {
                "city": {
                  "type": "string"
                },
                "zip": {
                  "type": "string"
                }
              }
            }
          }
        }));

        let out = transform_schema(input);

        let addr = out["properties"]["addr"].as_object().unwrap();
        assert_eq!(addr["type"], "object");
        assert_eq!(addr["properties"]["city"]["type"], "string");
        assert_eq!(addr["properties"]["zip"]["type"], "string");
        // Inlined object gets propertyOrdering.
        assert_eq!(addr["propertyOrdering"], json!(["city", "zip"]));
    }

    #[test]
    fn definitions_also_removed() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "x": {
              "$ref": "#/$defs/X"
            }
          },
          "definitions": {
            "X": {
              "type": "string"
            }
          }
        }));

        let out = transform_schema(input);

        assert!(out.get("definitions").is_none());
        assert_eq!(out["properties"]["x"]["type"], "string");
    }

    #[test]
    fn property_ordering_added_for_multiple_properties() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "first": {
              "type": "string"
            },
            "second": {
              "type": "integer"
            },
            "third": {
              "type": "boolean"
            }
          }
        }));

        let out = transform_schema(input);

        assert_eq!(out["propertyOrdering"], json!(["first", "second", "third"]));
    }

    #[test]
    fn property_ordering_not_added_for_single_property() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "only": {
              "type": "string"
            }
          }
        }));

        let out = transform_schema(input);

        assert!(out.get("propertyOrdering").is_none());
    }

    #[test]
    fn property_ordering_preserved_if_already_set() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "a": {
              "type": "string"
            },
            "b": {
              "type": "string"
            }
          },
          "propertyOrdering": [
            "b",
            "a"
          ]
        }));

        let out = transform_schema(input);

        // Existing ordering should not be overwritten.
        assert_eq!(out["propertyOrdering"], json!(["b", "a"]));
    }

    #[test]
    fn anyof_variants_processed() {
        let input = schema(json!({
          "anyOf": [
            {
              "type": "string",
              "const": "fixed"
            },
            {
              "type": "integer"
            }
          ]
        }));

        let out = transform_schema(input);

        let variants = out["anyOf"].as_array().unwrap();
        assert_eq!(variants.len(), 2);
        // const should be rewritten inside the variant.
        assert_eq!(variants[0]["enum"], json!(["fixed"]));
        assert!(variants[0].get("const").is_none());
        assert_eq!(variants[1]["type"], "integer");
    }

    #[test]
    fn anyof_with_ref_resolved() {
        let input = schema(json!({
          "anyOf": [
            {
              "$ref": "#/$defs/Str"
            },
            {
              "type": "integer"
            }
          ],
          "$defs": {
            "Str": {
              "type": "string"
            }
          }
        }));

        let out = transform_schema(input);

        let variants = out["anyOf"].as_array().unwrap();
        assert_eq!(variants[0]["type"], "string");
        assert_eq!(variants[1]["type"], "integer");
    }

    #[test]
    fn additional_properties_bool_preserved() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "name": {
              "type": "string"
            }
          },
          "additionalProperties": false
        }));

        let out = transform_schema(input);

        assert_eq!(out["additionalProperties"], json!(false));
    }

    #[test]
    fn additional_properties_schema_processed() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "name": {
              "type": "string"
            }
          },
          "additionalProperties": {
            "type": "string",
            "const": "extra"
          }
        }));

        let out = transform_schema(input);

        let additional = out["additionalProperties"].as_object().unwrap();
        assert_eq!(additional.get("const"), None);
        assert_eq!(additional["enum"], json!(["extra"]));
    }

    #[test]
    fn prefix_items_processed() {
        let input = schema(json!({
          "type": "array",
          "prefixItems": [
            {
              "type": "string",
              "const": "header"
            },
            {
              "type": "integer"
            }
          ]
        }));

        let out = transform_schema(input);

        let prefixes = out["prefixItems"].as_array().unwrap();
        assert_eq!(prefixes[0]["enum"], json!(["header"]));
        assert!(prefixes[0].get("const").is_none());
        assert_eq!(prefixes[1]["type"], "integer");
    }

    #[test]
    fn enum_preserved_unchanged() {
        let input = schema(json!({
          "type": "string",
          "enum": [
            "A",
            "B",
            "C"
          ]
        }));

        let out = transform_schema(input);

        assert_eq!(out["enum"], json!(["A", "B", "C"]));
    }

    #[test]
    fn supported_properties_preserved() {
        let input = schema(json!({
          "type": "integer",
          "minimum": 1,
          "maximum": 10,
          "description": "A number"
        }));

        let out = transform_schema(input);

        assert_eq!(out["type"], "integer");
        assert_eq!(out["minimum"], 1);
        assert_eq!(out["maximum"], 10);
        assert_eq!(out["description"], "A number");
    }

    /// The actual inquiry schema should transform correctly for Google.
    #[test]
    fn inquiry_schema_transforms_correctly() {
        let input = schema(json!({
          "type": "object",
          "properties": {
            "inquiry_id": {
              "type": "string",
              "const": "tool_call.fs_modify_file.call_a3b7c9d1"
            },
            "answer": {
              "type": "boolean"
            }
          },
          "required": [
            "inquiry_id",
            "answer"
          ],
          "additionalProperties": false
        }));

        let out = transform_schema(input);

        assert_eq!(
            Value::Object(out),
            json!({
                "type": "object",
                "required": ["inquiry_id", "answer"],
                "additionalProperties": false,
                "propertyOrdering": ["inquiry_id", "answer"],
                "properties": {
                    "inquiry_id": {
                        "type": "string",
                        "enum": ["tool_call.fs_modify_file.call_a3b7c9d1"]
                    },
                    "answer": {
                        "type": "boolean"
                    }
                }
            })
        );
    }

    /// The `title_schema` should pass through mostly unchanged.
    /// It has a single property so no `propertyOrdering` is added.
    #[test]
    fn title_schema_passes_through() {
        let input = crate::title::title_schema(3);
        let out = transform_schema(input.clone());

        assert_eq!(out, input);
    }

    /// Matches the example from the Python SDK docstring.
    #[test]
    fn sdk_docstring_example() {
        let input = schema(json!({
          "items": {
            "$ref": "#/$defs/CountryInfo"
          },
          "title": "Placeholder",
          "type": "array",
          "$defs": {
            "CountryInfo": {
              "properties": {
                "continent": {
                  "title": "Continent",
                  "type": "string"
                },
                "gdp": {
                  "title": "Gdp",
                  "type": "integer"
                }
              },
              "required": [
                "continent",
                "gdp"
              ],
              "title": "CountryInfo",
              "type": "object"
            }
          }
        }));

        let out = transform_schema(input);

        // $defs removed, $ref inlined, propertyOrdering added.
        assert_eq!(
            Value::Object(out),
            json!({
                "title": "Placeholder",
                "type": "array",
                "items": {
                    "properties": {
                        "continent": { "title": "Continent", "type": "string" },
                        "gdp": { "title": "Gdp", "type": "integer" }
                    },
                    "required": ["continent", "gdp"],
                    "title": "CountryInfo",
                    "type": "object",
                    "propertyOrdering": ["continent", "gdp"]
                }
            })
        );
    }
}

mod stream_error_classification {
    use std::time::Duration;

    use gemini_client_rs::{GeminiError, types};
    use serde_json::{Value, json};

    use crate::error::{StreamError, StreamErrorKind};

    /// A Gemini API error in the shape the client builds from a failed
    /// response: the HTTP status alongside the response body, which carries its
    /// own copy of the status as a `google.rpc.Status`.
    fn api_error(status: u64, message: &str) -> GeminiError {
        GeminiError::Api(json!({
            "status": status,
            "message": {"error": {"code": status, "message": message}},
        }))
    }

    /// A Gemini API error whose `google.rpc.Status` carries `details`.
    fn api_error_with_details(status: u64, message: &str, details: &Value) -> GeminiError {
        GeminiError::Api(json!({
            "status": status,
            "message": {
                "error": {"code": status, "message": message, "details": details},
            },
        }))
    }

    #[test]
    fn a_model_the_api_does_not_list_is_an_unknown_model() {
        let error = StreamError::from(api_error(
            404,
            "models/gemini-future-99 is not found for API version v1beta, or is not supported for \
             generateContent. Call ModelService.ListModels to see the list of available models \
             and their supported methods.",
        ));

        assert_eq!(error.kind, StreamErrorKind::UnknownModel);
        assert!(!error.is_retryable());
    }

    #[test]
    fn a_404_without_a_model_resource_is_not_an_unknown_model() {
        let error = StreamError::from(api_error(404, "Requested entity was not found."));

        assert_eq!(error.kind, StreamErrorKind::Other);
    }

    #[test]
    fn oversized_input_is_a_context_window_error() {
        let error = StreamError::from(api_error(
            400,
            "The input token count (1200000) exceeds the maximum number of tokens allowed \
             (1048576).",
        ));

        assert_eq!(error.kind, StreamErrorKind::ContextWindowExceeded);
        assert!(!error.is_retryable());
    }

    /// A 429 whose message reads like a window overflow must stay a retryable
    /// rate limit: the status code is authoritative and the message heuristic
    /// is only a fallback.
    ///
    /// The wording deliberately avoids the quota vocabulary, so the only thing
    /// standing between this error and a fatal `ContextWindowExceeded` is the
    /// status check.
    #[test]
    fn a_429_outranks_a_context_window_phrasing() {
        let error = StreamError::from(api_error(
            429,
            "Rate limit reached: too many tokens per minute for this project. Retry shortly.",
        ));

        assert_eq!(error.kind, StreamErrorKind::RateLimit);
        assert!(error.is_retryable());
    }

    #[test]
    fn a_503_service_unavailable_is_retryable() {
        let error = StreamError::from(api_error(
            503,
            "The model is overloaded. Please try again later.",
        ));

        assert_eq!(error.kind, StreamErrorKind::Transient);
        assert!(error.is_retryable());
    }

    #[test]
    fn a_503_with_a_retry_delay_preserves_the_duration() {
        let error = StreamError::from(api_error_with_details(
            503,
            "The service is currently unavailable.",
            &json!([{
                "@type": "type.googleapis.com/google.rpc.RetryInfo",
                "retryDelay": "25s"
            }]),
        ));

        assert_eq!(error.kind, StreamErrorKind::Transient);
        assert!(error.is_retryable());
        assert_eq!(error.retry_after, Some(Duration::from_secs(25)));
    }

    #[test]
    fn a_malformed_chunk_stays_fatal() {
        let data = r#"{"candidates": []}"#;
        let error = serde_json::from_str::<types::GenerateContentResponse>(data)
            .expect_err("a chunk without usage metadata is malformed");

        let error = StreamError::from(GeminiError::Json {
            data: data.to_owned(),
            error,
        });

        assert_eq!(error.kind, StreamErrorKind::Other);
        assert!(!error.is_retryable());
    }

    #[test]
    fn a_429_with_resource_exhausted_stays_rate_limit_and_retryable() {
        let error = StreamError::from(api_error(
            429,
            "Resource has been exhausted (e.g. check quota).",
        ));

        assert_eq!(error.kind, StreamErrorKind::RateLimit);
        assert!(error.is_retryable());
    }

    /// Gemini reports `retryDelay` as a `google.protobuf.Duration`, which in
    /// practice carries nine fractional digits.
    /// Whole seconds are the exception, so a parser that only accepts them
    /// reads no delay at all.
    #[test]
    fn a_429_with_a_fractional_retry_delay_rounds_up() {
        let error = StreamError::from(api_error_with_details(
            429,
            "Resource has been exhausted. Please retry in 45.837906927s.",
            &json!([{
                "@type": "type.googleapis.com/google.rpc.RetryInfo",
                "retryDelay": "45.837906927s"
            }]),
        ));

        assert_eq!(error.kind, StreamErrorKind::RateLimit);
        assert!(error.is_retryable());
        assert_eq!(error.retry_after, Some(Duration::from_secs(46)));
    }

    #[test]
    fn a_429_with_a_whole_second_retry_delay_extracts_duration() {
        let error = StreamError::from(api_error_with_details(
            429,
            "Resource has been exhausted.",
            &json!([{
                "@type": "type.googleapis.com/google.rpc.RetryInfo",
                "retryDelay": "30s"
            }]),
        ));

        assert_eq!(error.kind, StreamErrorKind::RateLimit);
        assert!(error.is_retryable());
        assert_eq!(error.retry_after, Some(Duration::from_secs(30)));
    }

    /// A per-minute limit clears on its own, so the reported delay is worth
    /// waiting out.
    #[test]
    fn a_429_violating_a_per_minute_quota_is_a_rate_limit() {
        let error = StreamError::from(api_error_with_details(
            429,
            "You exceeded your current quota, please check your plan and billing details.",
            &json!([
                {
                    "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                    "violations": [{
                        "quotaId": "GenerateRequestsPerMinutePerProjectPerModel-FreeTier"
                    }]
                },
                {
                    "@type": "type.googleapis.com/google.rpc.RetryInfo",
                    "retryDelay": "34.4s"
                }
            ]),
        ));

        assert_eq!(error.kind, StreamErrorKind::RateLimit);
        assert!(error.is_retryable());
        assert_eq!(error.retry_after, Some(Duration::from_secs(35)));
    }

    /// A daily allowance arrives on the same status code as a per-minute limit,
    /// but retrying cannot clear it, and the delay Gemini reports alongside it
    /// is not the time until the allowance resets.
    #[test]
    fn a_429_violating_a_daily_quota_is_fatal() {
        let error = StreamError::from(api_error_with_details(
            429,
            "You exceeded your current quota, please check your plan and billing details.",
            &json!([
                {
                    "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                    "violations": [{
                        "quotaId": "GenerateRequestsPerDayPerProjectPerModel-FreeTier",
                        "quotaValue": "50"
                    }]
                },
                {
                    "@type": "type.googleapis.com/google.rpc.RetryInfo",
                    "retryDelay": "51.9s"
                }
            ]),
        ));

        assert_eq!(error.kind, StreamErrorKind::InsufficientQuota);
        assert!(!error.is_retryable());
        assert_eq!(error.retry_after, None);
    }

    #[test]
    fn non_429_quota_exhaustion_is_fatal() {
        let error = StreamError::from(api_error(
            403,
            "Quota exceeded for quota metric 'queries' and limit 'QUOTA_FOR_INSTANCE'.",
        ));

        assert_eq!(error.kind, StreamErrorKind::InsufficientQuota);
        assert!(!error.is_retryable());
    }
}

mod service_tier_configuration {
    use jp_config::{
        PartialAppConfig, model::parameters::ServiceTier, providers::llm::google::GoogleConfig,
        types::json_value::JsonValue,
    };
    use jp_conversation::{ConversationStream, thread::Thread};
    use serde_json::json;

    use crate::{
        model::ModelDetails,
        provider::{Google, ProviderId},
        query::{ChatQuery, Truncation},
    };

    static PROVIDER: ProviderId = ProviderId::Google;

    /// Name of an environment variable that is always set, usable as a dummy
    /// API key.
    /// Windows has no `USER`.
    fn api_key_env() -> String {
        if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned()
    }

    fn google() -> Google {
        Google::try_from(&GoogleConfig {
            auth: vec![jp_config::providers::llm::AuthEntry::ApiKey(None)],
            api_key_env: api_key_env().into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            silence_allowance_secs: 300,
        })
        .unwrap()
    }

    fn query_with_tier(tier: Option<ServiceTier>) -> ChatQuery {
        let mut events = ConversationStream::new_test().with_turn("test");
        let mut delta = PartialAppConfig::empty();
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
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::Auto,
            truncation: Truncation::default(),
        }
    }

    fn request_tier(tier: Option<ServiceTier>) -> Option<serde_json::Value> {
        let model = ModelDetails::empty((PROVIDER, "gemini-2.5-flash").try_into().unwrap());
        let val = google()
            .request_value(&model, query_with_tier(tier))
            .unwrap();

        // The wire field is camelCase; a snake_case key would mean the request
        // type changed underneath us and the tier is silently not being sent.
        assert!(val.get("service_tier").is_none());

        val.get("serviceTier").cloned()
    }

    #[test]
    fn request_omits_the_tier_when_unset() {
        assert_eq!(request_tier(None), None);
    }

    #[test]
    fn request_omits_the_tier_for_off() {
        assert_eq!(request_tier(Some(ServiceTier::Off)), None);
    }

    #[test]
    fn request_serializes_each_supported_tier() {
        assert_eq!(request_tier(Some(ServiceTier::Flex)), Some(json!("flex")));
        assert_eq!(
            request_tier(Some(ServiceTier::Standard)),
            Some(json!("standard"))
        );
        assert_eq!(
            request_tier(Some(ServiceTier::Priority)),
            Some(json!("priority"))
        );
    }

    #[test]
    fn a_raw_other_parameter_no_longer_sets_the_tier() {
        // `service_tier` is a modelled parameter, so the catch-all map is not a
        // second way to reach it.
        let mut events = ConversationStream::new_test().with_turn("test");
        let mut delta = PartialAppConfig::empty();
        delta
            .assistant
            .model
            .parameters
            .other
            .get_or_insert_default()
            .insert("service_tier".to_owned(), JsonValue(json!("flex")));
        events.add_config_delta(delta);

        let query = ChatQuery {
            thread: Thread {
                system_prompt: None,
                sections: vec![],
                attachments: vec![],
                events,
            },
            tools: vec![],
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::Auto,
            truncation: Truncation::default(),
        };

        let model = ModelDetails::empty((PROVIDER, "gemini-2.5-flash").try_into().unwrap());
        let val = google().request_value(&model, query).unwrap();

        assert!(val.get("serviceTier").is_none());
        assert!(val.get("service_tier").is_none());
    }
}

mod silence_allowance {
    use std::time::Duration;

    use futures::StreamExt as _;
    use jp_config::providers::llm::{AuthEntry, google::GoogleConfig};
    use jp_conversation::{ConversationStream, thread::Thread};
    use tokio::net::TcpListener;

    use crate::{
        event::Event,
        model::ModelDetails,
        provider::{DynProvider as _, Google, ProviderId},
        query::{ChatQuery, Truncation},
    };

    /// Start a request against a server that accepts the connection and never
    /// answers, and return the first item seen within `wait`.
    ///
    /// The listener never calls `accept`: the kernel completes the handshake
    /// from its backlog, so the request is sent and no byte comes back.
    async fn first_item_from_silent_server(
        silence_allowance_secs: u32,
        wait: Duration,
    ) -> Option<Event> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1beta", listener.local_addr().unwrap());
        let google = Google::try_from(&GoogleConfig {
            auth: vec![AuthEntry::ApiKey(None)],
            api_key_env: if cfg!(windows) { "USERNAME" } else { "USER" }.into(),
            base_url,
            silence_allowance_secs,
        })
        .unwrap();
        let model = ModelDetails::empty((ProviderId::Google, "gemini-4-argon").try_into().unwrap());
        let query = ChatQuery {
            thread: Thread {
                system_prompt: None,
                sections: vec![],
                attachments: vec![],
                events: ConversationStream::new_test().with_turn("test"),
            },
            tools: vec![],
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::Auto,
            truncation: Truncation::default(),
        };

        let mut stream = google.chat_completion_stream(&model, query).await.unwrap();
        let item = tokio::time::timeout(wait, stream.next())
            .await
            .ok()
            .flatten();
        drop(listener);

        item.map(Result::unwrap)
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_request_gets_keepalives_within_the_allowance() {
        let item = first_item_from_silent_server(300, Duration::from_secs(7)).await;

        assert!(matches!(item, Some(Event::KeepAlive)), "{item:?}");
    }

    // `0` leaves the request to the caller's idle timeout alone, as for other
    // providers: nothing at all arrives from a server that does not answer.
    #[tokio::test(start_paused = true)]
    async fn a_zero_allowance_sends_no_keepalives() {
        let item = first_item_from_silent_server(0, Duration::from_secs(7)).await;

        assert!(item.is_none(), "{item:?}");
    }
}

mod streamed_response {
    use std::env;

    use futures::StreamExt as _;
    use jp_config::providers::llm::{AuthEntry, google::GoogleConfig};
    use jp_conversation::{ConversationStream, thread::Thread};
    use jp_test::mock::{MockServer, POST};

    use crate::{
        error::{StreamError, StreamErrorKind},
        event::{Event, FinishReason},
        model::ModelDetails,
        provider::{DynProvider as _, Google, ProviderId},
        query::{ChatQuery, Truncation},
    };

    /// Stream a query against a server that responds with HTTP 200 and
    /// `sse_body`, returning every item the provider yields.
    async fn stream_items(sse_body: &str) -> Vec<Result<Event, StreamError>> {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/v1beta/models/gemini-4-argon:streamGenerateContent");
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body(sse_body);
            })
            .await;

        let google = Google::try_from(&GoogleConfig {
            auth: vec![AuthEntry::ApiKey(None)],
            api_key_env: if cfg!(windows) { "USERNAME" } else { "USER" }.into(),
            base_url: format!("{}/v1beta", server.base_url()),
            silence_allowance_secs: 0,
        })
        .unwrap();
        let model = ModelDetails::empty((ProviderId::Google, "gemini-4-argon").try_into().unwrap());
        let query = ChatQuery {
            thread: Thread {
                system_prompt: None,
                sections: vec![],
                attachments: vec![],
                events: ConversationStream::new_test().with_turn("test"),
            },
            tools: vec![],
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::Auto,
            truncation: Truncation::default(),
        };

        google
            .chat_completion_stream(&model, query)
            .await
            .unwrap()
            .collect()
            .await
    }

    /// Build an SSE response chunk whose `usageMetadata.serviceTier` is `tier`.
    fn chunk_served_from(tier: &str) -> String {
        format!(
            "data: {{\"candidates\": [{{\"content\": {{\"parts\": [{{\"text\": \"Hi\"}}], \
             \"role\": \"model\"}}, \"finishReason\": \"STOP\", \"index\": 0}}], \
             \"usageMetadata\": {{\"promptTokenCount\": 1, \"candidatesTokenCount\": 1, \
             \"totalTokenCount\": 2, \"serviceTier\": \"{tier}\"}}}}\n\n"
        )
    }

    /// The key never appears in a request URL, which `reqwest` prints in its
    /// error messages.
    #[tokio::test]
    async fn the_api_key_is_sent_in_a_header_and_not_in_the_url() {
        let key_env = if cfg!(windows) { "USERNAME" } else { "USER" };
        let key = env::var(key_env).unwrap();
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/v1beta/models/gemini-4-argon:streamGenerateContent")
                    .header("x-goog-api-key", &key)
                    .query_param_missing("key");
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body(chunk_served_from("standard"));
            })
            .await;

        let google = Google::try_from(&GoogleConfig {
            auth: vec![AuthEntry::ApiKey(None)],
            api_key_env: key_env.into(),
            base_url: format!("{}/v1beta", server.base_url()),
            silence_allowance_secs: 0,
        })
        .unwrap();
        let model = ModelDetails::empty((ProviderId::Google, "gemini-4-argon").try_into().unwrap());
        let query = ChatQuery {
            thread: Thread {
                system_prompt: None,
                sections: vec![],
                attachments: vec![],
                events: ConversationStream::new_test().with_turn("test"),
            },
            tools: vec![],
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::Auto,
            truncation: Truncation::default(),
        };

        let items: Vec<_> = google
            .chat_completion_stream(&model, query)
            .await
            .unwrap()
            .collect()
            .await;

        mock.assert_calls_async(1).await;
        assert!(
            matches!(
                items.last(),
                Some(Ok(Event::Finished(FinishReason::Completed)))
            ),
            "{items:?}"
        );
    }

    /// Google can report an error as an SSE event after returning HTTP 200.
    #[tokio::test]
    async fn a_503_sent_in_an_open_stream_is_retryable() {
        let items = stream_items(
            "data: {\"error\": {\"code\": 503,\"message\": \"This model is currently experiencing \
             high demand. Spikes in demand are usually temporary. Please try again \
             later.\",\"status\": \"UNAVAILABLE\"}}\n\n",
        )
        .await;

        let error = items
            .into_iter()
            .find_map(Result::err)
            .expect("the error event must surface as an error");
        assert_eq!(error.kind, StreamErrorKind::Transient);
        assert!(error.is_retryable());
    }

    /// Gemini documents `unspecified` as a served tier and may add unknown
    /// tiers; neither should fail deserialization.
    #[tokio::test]
    async fn any_reported_served_tier_parses_successfully() {
        for tier in ["unspecified", "standard", "flex", "priority", "ultrafast"] {
            let items = stream_items(&chunk_served_from(tier)).await;

            let events = items
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .unwrap_or_else(|error| panic!("served tier `{tier}`: {error}"));
            assert_eq!(
                events.last(),
                Some(&Event::Finished(FinishReason::Completed)),
                "served tier `{tier}`"
            );
        }
    }
}
