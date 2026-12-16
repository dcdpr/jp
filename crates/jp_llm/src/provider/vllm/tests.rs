use jp_config::{
    assistant::{sections::SectionConfig, tool_choice::ToolChoice},
    model::parameters::{PartialCustomReasoningConfig, PartialReasoningConfig, ReasoningEffort},
};
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse, ToolCallRequest, ToolCallResponse},
    thread::Thread,
};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Map, Value, json};

use super::*;
use crate::query::Truncation;

/// Guidance rejects a `format` it does not implement, so one goes as a hint.
#[test]
fn structured_output_hints_an_unimplemented_format() {
    let format = response_format(
        json_schema_dialect(SchemaSurface::Output),
        serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "at": { "type": "string", "format": "date-time" },
                "phone": { "type": "string", "format": "phone" }
            }
        }))
        .unwrap(),
    );

    assert_eq!(
        format["json_schema"]["schema"]["properties"],
        json!({
            "at": { "type": "string", "format": "date-time" },
            "phone": { "type": "string", "description": "{format: \"phone\"}" }
        })
    );
}

#[path = "test_support.rs"]
pub(crate) mod test_support;

fn qwen_model() -> VllmModel {
    serde_json::from_value(json!({
        "id": "Qwen/Qwen3-8B",
        "object": "model",
        "owned_by": "vllm",
        "max_model_len": 40_960,
    }))
    .unwrap()
}

fn qwen_details() -> ModelDetails {
    ModelDetails::empty((PROVIDER, "Qwen/Qwen3-8B").try_into().unwrap())
}

fn query(events: ConversationStream, tools: Vec<ToolDefinition>) -> ChatQuery {
    ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            attachments: vec![],
            events,
        },
        tools,
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    }
}

fn body_with_reasoning(reasoning: PartialReasoningConfig) -> Value {
    let mut events = ConversationStream::new_test().with_turn("Hello");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.reasoning = Some(reasoning);
    events.add_config_delta(delta);

    let (body, ..) = create_request(&qwen_details(), query(events, vec![])).unwrap();
    body
}

fn effort(effort: ReasoningEffort) -> PartialReasoningConfig {
    PartialReasoningConfig::Custom(PartialCustomReasoningConfig {
        effort: Some(effort),
        exclude: None,
    })
}

#[test]
fn map_model_keeps_full_id_and_reads_max_model_len() {
    let details = map_model(&qwen_model()).unwrap();

    assert_eq!(details.id.name.as_ref(), "Qwen/Qwen3-8B");
    assert_eq!(details.context_window, Some(40_960));
    assert_eq!(details.reasoning, None);
}

#[test]
fn create_request_plain_message() {
    // Reasoning is unset in the default test config, so no reasoning fields
    // are sent.
    let events = ConversationStream::new_test().with_turn("Hello");

    let (body, is_structured, _) = create_request(&qwen_details(), query(events, vec![])).unwrap();

    assert!(!is_structured);
    assert_eq!(
        body,
        json!({
            "model": "Qwen/Qwen3-8B",
            "messages": [{ "role": "user", "content": "Hello" }],
            "stream": true,
        })
    );
}

#[test]
fn create_request_joins_system_parts_into_one_message() {
    // Regression: vLLM renders through the served model's own chat template,
    // and several templates reject a system message that isn't first.
    let query = ChatQuery {
        thread: Thread {
            system_prompt: Some("You are JP.".to_owned()),
            sections: vec![
                SectionConfig::default().with_content("Rule 1."),
                SectionConfig::default().with_content("Rule 2."),
            ],
            attachments: vec![],
            events: ConversationStream::new_test().with_turn("test"),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (body, ..) = create_request(&qwen_details(), query).unwrap();

    assert_eq!(
        body["messages"],
        json!([
            { "role": "system", "content": "You are JP.\n\nRule 1.\n\nRule 2." },
            { "role": "user", "content": "test" },
        ])
    );
}

#[test]
fn create_request_forwards_sampling_parameters() {
    // `top_k` is a vLLM extension to the OpenAI body, not part of the dialect.
    // A Qwen3 deployment is usually configured with one alongside `top_p`.
    let mut events = ConversationStream::new_test().with_turn("Hello");
    let mut delta = jp_config::PartialAppConfig::empty();
    delta.assistant.model.parameters.temperature = Some(0.5);
    delta.assistant.model.parameters.top_p = Some(0.75);
    delta.assistant.model.parameters.top_k = Some(20);
    delta.assistant.model.parameters.max_tokens = Some(256);
    events.add_config_delta(delta);

    let (body, ..) = create_request(&qwen_details(), query(events, vec![])).unwrap();

    assert_eq!(
        body,
        json!({
            "model": "Qwen/Qwen3-8B",
            "messages": [{ "role": "user", "content": "Hello" }],
            "stream": true,
            "temperature": 0.5,
            "top_p": 0.75,
            "top_k": 20,
            "max_tokens": 256,
        })
    );
}

#[test]
fn create_request_asks_the_template_to_think_when_reasoning_is_on() {
    let body = body_with_reasoning(PartialReasoningConfig::Auto);

    assert_eq!(
        body["chat_template_kwargs"],
        json!({ "enable_thinking": true, "thinking": true })
    );
    // `Auto` enables thinking without setting an effort level.
    assert!(body.get("reasoning_effort").is_none());
    assert!(body.get("reasoning_format").is_none());
}

#[test]
fn create_request_off_disables_thinking() {
    let body = body_with_reasoning(PartialReasoningConfig::Off);

    assert_eq!(body["reasoning_effort"], json!("none"));
    // The server derives the thinking switch from the effort, honoring
    // `--reasoning-effort-map`; an explicit kwarg would override that map.
    assert!(body.get("chat_template_kwargs").is_none());
}

#[test]
fn create_request_none_effort_disables_thinking() {
    let body = body_with_reasoning(effort(ReasoningEffort::None));

    assert_eq!(body["reasoning_effort"], json!("none"));
    assert!(body.get("chat_template_kwargs").is_none());
}

#[test]
fn create_request_sends_the_effort_level() {
    let body = body_with_reasoning(effort(ReasoningEffort::High));

    assert_eq!(body["reasoning_effort"], json!("high"));
    assert!(body.get("chat_template_kwargs").is_none());
}

#[test]
fn create_request_maps_xlow_to_minimal() {
    // vLLM's effort vocabulary has no `xlow`; `minimal` is its lowest level.
    // An operator may map `minimal` to `none` with `--reasoning-effort-map`,
    // which only takes effect when the request sends no thinking kwarg.
    let body = body_with_reasoning(effort(ReasoningEffort::Xlow));

    assert_eq!(body["reasoning_effort"], json!("minimal"));
    assert!(body.get("chat_template_kwargs").is_none());
}

#[test]
fn create_request_sends_a_token_effort_as_a_thinking_budget() {
    let body = body_with_reasoning(effort(ReasoningEffort::Absolute(2048.into())));

    assert_eq!(body["thinking_token_budget"], json!(2048));
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(
        body["chat_template_kwargs"],
        json!({ "enable_thinking": true, "thinking": true })
    );
}

#[test]
fn create_request_tool_call_round_trip() {
    let mut events = ConversationStream::new_test().with_turn("Read the file");
    events.extend([
        ConversationEvent::now(ToolCallRequest {
            id: "call_1".into(),
            name: "read_file".into(),
            arguments: serde_json::from_value(json!({
              "path": "a.txt"
            }))
            .unwrap(),
        }),
        ConversationEvent::now(ToolCallResponse {
            id: "call_1".into(),
            result: Ok("contents".into()),
        }),
    ]);

    let tool = ToolDefinition {
        name: "read_file".into(),
        docs: ToolDocs {
            summary: Some("Read a file.".into()),
            ..ToolDocs::default()
        },
        parameters: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"],
        }),
    };

    let (body, ..) = create_request(&qwen_details(), query(events, vec![tool])).unwrap();

    assert_eq!(
        body["messages"],
        json!([
            { "role": "user", "content": "Read the file" },
            {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "read_file", "arguments": "{\"path\":\"a.txt\"}" },
                }],
            },
            { "role": "tool", "tool_call_id": "call_1", "content": "contents" },
        ])
    );
    assert_eq!(body["tool_choice"], json!("auto"));
    assert_eq!(
        body["tools"],
        json!([{
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a file.",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"],
                    "additionalProperties": false,
                },
                "strict": true,
            },
        }])
    );
}

#[test]
fn create_request_structured_schema() {
    let schema: Map<String, serde_json::Value> = serde_json::from_value(json!({
        "type": "object",
        "properties": { "answer": { "type": "string" } },
    }))
    .unwrap();
    let events = ConversationStream::new_test().with_turn(ChatRequest {
        content: "Answer".into(),
        schema: Some(schema),
        author: None,
    });

    let (body, is_structured, _) = create_request(&qwen_details(), query(events, vec![])).unwrap();

    assert!(is_structured);
    assert_eq!(
        body["response_format"],
        json!({
            "type": "json_schema",
            "json_schema": {
                "name": "structured_output",
                "schema": {
                    "type": "object",
                    "properties": { "answer": { "type": "string" } },
                },
                "strict": true,
            },
        })
    );
}

#[test]
fn create_request_keeps_assistant_history() {
    let mut events = ConversationStream::new_test().with_turn("Hi");
    events.extend([ConversationEvent::now(ChatResponse::message("Hello!"))]);
    let events = events.with_turn("Again");

    let (body, ..) = create_request(&qwen_details(), query(events, vec![])).unwrap();

    assert_eq!(
        body["messages"],
        json!([
            { "role": "user", "content": "Hi" },
            { "role": "assistant", "content": "Hello!" },
            { "role": "user", "content": "Again" },
        ])
    );
}
