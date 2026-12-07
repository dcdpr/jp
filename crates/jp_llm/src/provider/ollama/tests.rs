use std::{
    fmt,
    sync::{Arc, Mutex},
};

use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::json;
use tracing::{
    Event as TracingEvent, Level, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt as _},
    registry,
};

use super::*;
use crate::query::Truncation;

#[path = "test_support.rs"]
pub(crate) mod test_support;

#[test]
fn an_unknown_model_body_yields_its_message() {
    assert_eq!(
        unknown_model_message(r#"{"error":"model 'foobarbaz' not found"}"#).as_deref(),
        Some("model 'foobarbaz' not found")
    );
}

#[test]
fn other_error_bodies_are_not_an_unknown_model() {
    assert_eq!(
        unknown_model_message(r#"{"error":"json: cannot unmarshal string"}"#),
        None
    );
    assert_eq!(unknown_model_message("404 page not found"), None);
}

/// Ollama drops `$ref` while decoding a tool's parameters, so a referenced type
/// has to arrive expanded or the model sees a property with no type.
#[test]
fn tool_references_are_expanded() {
    let tools = vec![ToolDefinition {
        name: "crate_search_items".to_owned(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object",
            "properties": {
                "kinds": { "type": "array", "items": { "$ref": "#/$defs/EntryType" } }
            },
            "required": ["kinds"],
            "$defs": { "EntryType": { "type": "string", "enum": ["Enum", "Method"] } }
        }),
    }];

    let converted = convert_tools(tools).expect("tools convert");
    let parameters = serde_json::to_value(&converted[0].function.parameters).expect("serializes");

    assert_eq!(
        parameters,
        json!({
            "type": "object",
            "properties": {
                "kinds": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["Enum", "Method"] }
                }
            },
            "required": ["kinds"]
        })
    );
}

/// The whole document is sent, not just its properties: Ollama reads `type` and
/// `required` from the same object.
#[test]
fn tool_parameters_keep_the_schema_document() {
    let tools = vec![ToolDefinition {
        name: "read_file".to_owned(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];

    let converted = convert_tools(tools).expect("tools convert");
    let parameters = serde_json::to_value(&converted[0].function.parameters).expect("serializes");

    assert_eq!(parameters["type"], json!("object"));
    assert_eq!(parameters["required"], json!(["path"]));
}

/// Build a query whose only config is an explicit reasoning setting.
fn reasoning_query(
    reasoning: Option<jp_config::model::parameters::PartialReasoningConfig>,
) -> ChatQuery {
    let mut events = jp_conversation::ConversationStream::new_test().with_turn("test");

    if let Some(reasoning) = reasoning {
        let mut delta = jp_config::PartialAppConfig::empty();
        delta.assistant.model.parameters.reasoning = Some(reasoning);
        events.add_config_delta(delta);
    }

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

fn think_flag(
    details: &ModelDetails,
    reasoning: Option<jp_config::model::parameters::PartialReasoningConfig>,
) -> bool {
    let (request, _) = create_request(details, reasoning_query(reasoning)).unwrap();
    serde_json::to_value(request).unwrap()["think"]
        .as_bool()
        .expect("request carries an explicit think flag")
}

/// A model advertising no `thinking` capability must not be asked to think,
/// even when the caller enables reasoning: Ollama rejects the request outright.
#[test]
fn create_request_does_not_ask_unsupported_model_to_think() {
    let mut details = ModelDetails::empty((PROVIDER, "llama3:latest").try_into().unwrap());
    details.reasoning = Some(ReasoningDetails::unsupported());

    assert!(!think_flag(
        &details,
        Some(jp_config::model::parameters::PartialReasoningConfig::Auto)
    ));
    assert!(!think_flag(
        &details,
        Some(
            jp_config::model::parameters::PartialReasoningConfig::Custom(
                jp_config::model::parameters::PartialCustomReasoningConfig {
                    effort: Some(jp_config::model::parameters::ReasoningEffort::High),
                    exclude: Some(false),
                },
            )
        )
    ));
}

/// A model whose support is unknown still honours an explicit request, leaving
/// the provider to reject it if the model genuinely cannot think.
#[test]
fn create_request_asks_unknown_model_to_think_when_requested() {
    let details = ModelDetails::empty((PROVIDER, "future-model-99").try_into().unwrap());
    assert_eq!(details.reasoning, None, "fixture must be unknown");

    assert!(think_flag(
        &details,
        Some(jp_config::model::parameters::PartialReasoningConfig::Auto)
    ));
}

/// Reasoning left unconfigured, or explicitly off, never asks the model to
/// think.
#[test]
fn create_request_does_not_think_when_unconfigured_or_off() {
    let details = ModelDetails::empty((PROVIDER, "future-model-99").try_into().unwrap());

    assert!(!think_flag(&details, None));
    assert!(!think_flag(
        &details,
        Some(jp_config::model::parameters::PartialReasoningConfig::Off)
    ));
}

/// Collects the messages of `WARN` events this module emits.
#[derive(Clone, Default)]
struct WarningCapture(Arc<Mutex<Vec<String>>>);

struct MessageVisitor(Option<String>);

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = Some(format!("{value:?}"));
        }
    }
}

impl<S: Subscriber> Layer<S> for WarningCapture {
    fn on_event(&self, event: &TracingEvent<'_>, _: Context<'_, S>) {
        let metadata = event.metadata();
        if *metadata.level() != Level::WARN || metadata.target() != "jp_llm::provider::ollama" {
            return;
        }
        let mut visitor = MessageVisitor(None);
        event.record(&mut visitor);
        if let Some(message) = visitor.0 {
            self.0.lock().unwrap().push(message);
        }
    }
}

/// The `keep_alive` value a request sends Ollama for the given model
/// parameters, and the warnings building the request emitted.
fn keep_alive_wire(parameters: &Value) -> (Result<Value>, Vec<String>) {
    let delta: jp_config::PartialAppConfig = serde_json::from_value(json!({
        "assistant": { "model": { "parameters": parameters } }
    }))
    .unwrap();

    let mut query = reasoning_query(None);
    query.thread.events.add_config_delta(delta);

    let details = ModelDetails::empty((PROVIDER, "llama3:latest").try_into().unwrap());
    let capture = WarningCapture::default();
    let result = tracing::subscriber::with_default(registry().with(capture.clone()), || {
        create_request(&details, query)
    });

    let wire =
        result.map(|(request, _)| serde_json::to_value(request).unwrap()["keep_alive"].clone());
    let warnings = capture.0.lock().unwrap().clone();
    (wire, warnings)
}

const DEPRECATED: &str = "Model parameter `keep_alive` is deprecated, use `keep_alive_secs` \
                          instead. A bare number in `keep_alive` counts minutes, in \
                          `keep_alive_secs` seconds.";

/// The wire value for `keep_alive_secs = value`, asserting no warning.
fn secs_wire(value: &Value) -> Value {
    let (wire, warnings) = keep_alive_wire(&json!({ "keep_alive_secs": value }));
    assert_eq!(warnings, Vec::<String>::new());
    wire.unwrap()
}

/// The wire value for the deprecated `keep_alive = value`, asserting the
/// deprecation warning.
fn legacy_wire(value: &Value) -> Value {
    let (wire, warnings) = keep_alive_wire(&json!({ "keep_alive": value }));
    assert_eq!(warnings, [DEPRECATED]);
    wire.unwrap()
}

#[test]
fn keep_alive_secs_sends_a_duration_string_as_seconds() {
    assert_eq!(secs_wire(&json!("24h")), json!("86400s"));
    assert_eq!(secs_wire(&json!("1h 30m")), json!("5400s"));
    assert_eq!(secs_wire(&json!("90s")), json!("90s"));
}

#[test]
fn keep_alive_secs_counts_a_bare_number_in_seconds() {
    assert_eq!(secs_wire(&json!("1440")), json!("1440s"));
    assert_eq!(secs_wire(&json!(30)), json!("30s"));
}

#[test]
fn keep_alive_secs_keeps_the_model_loaded_when_negative_and_unloads_at_zero() {
    assert_eq!(secs_wire(&json!("-1")), json!(-1));
    assert_eq!(secs_wire(&json!(-1)), json!(-1));
    assert_eq!(secs_wire(&json!(0)), json!(0));
    assert_eq!(secs_wire(&json!("0s")), json!(0));
}

#[test]
fn deprecated_keep_alive_counts_a_bare_number_in_minutes() {
    assert_eq!(legacy_wire(&json!("1440")), json!("1440m"));
    assert_eq!(legacy_wire(&json!(30)), json!("30m"));
}

#[test]
fn deprecated_keep_alive_accepts_duration_strings_and_the_special_values() {
    assert_eq!(legacy_wire(&json!("24h")), json!("86400s"));
    assert_eq!(legacy_wire(&json!("5m")), json!("300s"));
    assert_eq!(legacy_wire(&json!("-1")), json!(-1));
    assert_eq!(legacy_wire(&json!(0)), json!(0));
}

#[test]
fn keep_alive_secs_wins_over_the_deprecated_keep_alive() {
    let (wire, warnings) = keep_alive_wire(&json!({ "keep_alive": 30, "keep_alive_secs": 30 }));

    assert_eq!(wire.unwrap(), json!("30s"));
    assert_eq!(warnings, ["Model parameter `keep_alive` is deprecated \
                           and ignored because `keep_alive_secs` is also \
                           set."]);
}

#[test]
fn deprecated_keep_alive_names_minutes_when_rejecting_a_value() {
    let (wire, _) = keep_alive_wire(&json!({ "keep_alive": true }));

    assert_eq!(
        wire.unwrap_err().to_string(),
        "Invalid model parameter `keep_alive` = true: expected a number of minutes or a duration \
         such as \"24h\""
    );
}

#[test]
fn keep_alive_is_omitted_when_unset() {
    let details = ModelDetails::empty((PROVIDER, "llama3:latest").try_into().unwrap());
    let (request, _) = create_request(&details, reasoning_query(None)).unwrap();

    assert_eq!(
        serde_json::to_value(request).unwrap()["keep_alive"],
        Value::Null
    );
}

#[test]
fn keep_alive_secs_rejects_a_value_it_cannot_send() {
    let error = |value| {
        keep_alive_wire(&json!({ "keep_alive_secs": value }))
            .0
            .unwrap_err()
            .to_string()
    };

    assert_eq!(
        error(json!("soon")),
        "Invalid model parameter `keep_alive_secs` = \"soon\": `soon` is not a number of seconds \
         or a duration such as `90s`, `5m` or `24h`: expected number at 0"
    );
    assert_eq!(
        error(json!("1500ms")),
        "Invalid model parameter `keep_alive_secs` = \"1500ms\": `1500ms` is not a whole number \
         of seconds"
    );
    assert_eq!(
        error(json!(true)),
        "Invalid model parameter `keep_alive_secs` = true: expected a number of seconds or a \
         duration such as \"24h\""
    );
}

/// Ollama reports the trained context length per model, so it is used rather
/// than left unknown.
/// A model advertising `thinking` keeps its reasoning support unknown, since no
/// effort ladder is reported to derive one from.
#[test]
fn map_model_uses_reported_context_and_capabilities() {
    let model: LocalModel = serde_json::from_value(serde_json::json!({
        "name": "qwen3.5:9b",
        "modified_at": "2026-03-06T03:05:33.981620282+01:00",
        "size": 6_594_474_711_u64,
        "details": {"family": "qwen35", "context_length": 262_144},
        "capabilities": ["vision", "completion", "tools", "thinking"],
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.context_window, Some(262_144));
    // Reports thinking, but no ladder, so support stays unknown.
    assert_eq!(details.reasoning, None);
    // `/api/tags` reports no generation ceiling.
    assert_eq!(details.max_output_tokens, None);
}

/// A model whose reported capabilities omit `thinking` does not reason.
#[test]
fn map_model_without_thinking_capability_is_unsupported() {
    let model: LocalModel = serde_json::from_value(serde_json::json!({
        "name": "llama3:latest",
        "modified_at": "2025-09-16T21:31:42.798881306+02:00",
        "size": 4_661_224_676_u64,
        "details": {"family": "llama", "context_length": 8_192},
        "capabilities": ["completion"],
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.reasoning, Some(ReasoningDetails::unsupported()));
    assert_eq!(details.context_window, Some(8_192));
}

/// When Ollama returns `"arguments": null` for a parameterless tool call,
/// `map_event` normalizes it to `"{}"` so `EventBuilder` accepts it as an empty
/// argument object.
#[test]
fn a_tool_call_with_null_arguments_streams_an_empty_object() {
    let response: ChatMessageResponse = serde_json::from_value(json!({
        "model": "llama3:latest",
        "created_at": "2025-09-16T21:31:42.798881306+02:00",
        "message": {
            "role": "assistant",
            "content": "",
            "tool_calls": [{ "function": { "name": "git_status", "arguments": null } }],
        },
        "done": true,
    }))
    .unwrap();

    let events = map_event(response, false, &mut false);

    assert_eq!(events, vec![
        Event::flush(0),
        Event::tool_call_start(2, "git_status_2", "git_status"),
        Event::tool_call_args(2, "{}"),
        Event::flush(2),
        Event::flush(1),
        Event::Finished(FinishReason::Completed),
    ]);
}

/// An Ollama version that reports no capabilities leaves support unknown,
/// rather than an empty list being read as "this model does not reason".
#[test]
fn map_model_without_reported_capabilities_stays_unknown() {
    let model: LocalModel = serde_json::from_value(serde_json::json!({
        "name": "legacy:7b",
        "modified_at": "",
        "size": 0,
    }))
    .unwrap();

    let details = map_model(model).unwrap();

    assert_eq!(details.reasoning, None);
    assert_eq!(details.context_window, None);
}
