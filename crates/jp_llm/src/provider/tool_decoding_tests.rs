use futures::{StreamExt as _, stream};
use jp_config::{model::id::ProviderId, providers::llm::LlmProviderConfig};
use jp_conversation::{ConversationStream, thread::ThreadBuilder};
use jp_test::mock::{MockServer, POST};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Value, json};

use crate::{
    EventStream,
    decoding::SchemaDecoders,
    event::Event,
    event_builder::EventBuilder,
    model::ModelDetails,
    provider::{get_provider, openai},
    query::ChatQuery,
    schema::{Hints, JsonSchemaDialect, SchemaSurface, StrictMode, adapt},
};

async fn assemble(schema: &Value, strict: bool, arguments: &str) -> Value {
    let dialect = if strict {
        openai::JSON_SCHEMA_DIALECT
    } else {
        JsonSchemaDialect::new(StrictMode::Unavailable)
    };
    let adapted = adapt(schema, dialect, SchemaSurface::Tool, Hints::Full);
    assert_eq!(adapted.strict, strict);
    let mut decoders = SchemaDecoders::default();
    decoders.insert("search", adapted.decoding);
    let events: EventStream = stream::iter(vec![
        Ok(Event::tool_call_start(0, "call_1", "search")),
        Ok(Event::tool_call_args(0, arguments)),
        Ok(Event::flush(0)),
    ])
    .boxed();
    let mut events = decoders.attach(events);
    let mut builder = EventBuilder::new();
    let mut requests = vec![];
    while let Some(event) = events.next().await {
        match event.unwrap() {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                let event = builder.handle_flush(index, metadata).unwrap().unwrap();
                let request = event.into_tool_call_request().unwrap();
                assert_eq!(request.id, "call_1");
                assert_eq!(request.name, "search");
                requests.push(Value::Object(request.arguments));
            }
            _ => panic!("unexpected event"),
        }
    }
    assert_eq!(requests.len(), 1);
    requests.remove(0)
}

#[tokio::test]
async fn strict_tool_omission_round_trip() {
    let schema = json!({
        "type": "object",
        "required": ["query"],
        "properties": {
            "query": {"type": "string"},
            "kinds": {"type": "array", "items": {"type": "string"}, "default": ["Function"]},
            "version": {"type": "string", "default": "latest"}
        }
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"query":"parse_document","kinds":null,"version":null}"#
        )
        .await,
        json!({"query": "parse_document"})
    );
}

#[tokio::test]
async fn strict_tool_preserves_source_nulls_and_explicit_values() {
    let schema = json!({
        "type": "object",
        "required": ["required"],
        "properties": {
            "required": {"type": "string"},
            "nullable": {"type": ["string", "null"], "default": "fallback"},
            "union": {"anyOf": [{"type": "string"}, {"type": "null"}]},
            "kinds": {"type": "array", "items": {"type": "string"}}
        }
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"required":null,"nullable":null,"union":null,"kinds":[]}"#
        )
        .await,
        json!({"required": null, "nullable": null, "union": null, "kinds": []})
    );
}

#[tokio::test]
async fn strict_tool_decodes_nested_objects_and_array_items() {
    let schema = json!({
        "type": "object",
        "properties": {
            "options": {"type": "object", "properties": {"limit": {"type": "integer"}}},
            "rows": {"type": "array", "items": {
                "type": "object", "properties": {"label": {"type": "string"}}
            }}
        }
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"options":{"limit":null},"rows":[{"label":null},{"label":"kept"},null]}"#
        )
        .await,
        json!({"options": {}, "rows": [{}, {"label": "kept"}, null]})
    );
}

const OPENAI_CALL: &str = r#"event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"sequence_number":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"search","arguments":""}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"sequence_number":1,"delta":"{\"query\":\"parse_document\",\"kinds\":null}"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"sequence_number":2,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"search","arguments":"{\"query\":\"parse_document\",\"kinds\":null}","status":"completed"}}

"#;

const CHAT_CALL: &str = r#"data: {"id":"chat_1","object":"chat.completion.chunk","created":0,"model":"test","provider":"test","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"search","arguments":"{\"query\":\"parse_document\",\"kinds\":null}"}}]},"finish_reason":null}]}

data: {"id":"chat_1","object":"chat.completion.chunk","created":0,"model":"test","provider":"test","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;

async fn provider_round_trip(provider_id: ProviderId, body: &'static str, streaming: bool) {
    let server = MockServer::start_async().await;
    let endpoint = server
        .mock_async(|when, then| {
            when.method(POST);
            then.status(200)
                .header(
                    "content-type",
                    if streaming {
                        "text/event-stream"
                    } else {
                        "application/json"
                    },
                )
                .body(body);
        })
        .await;
    let mut config = LlmProviderConfig::default();
    let key_env = if cfg!(windows) { "USERNAME" } else { "USER" };
    config.openai.api_key_env = key_env.into();
    config.openai.base_url_env = String::new();
    config.openai.base_url = server.base_url();
    config.openrouter.api_key_env = key_env.into();
    config.openrouter.base_url = server.base_url();
    config.llamacpp.base_url = server.base_url();
    config.vllm.api_key_env = key_env.into();
    config.vllm.base_url = server.base_url();
    let provider = get_provider(provider_id, &config).unwrap();
    let mut model = ModelDetails::empty((provider_id, "test").try_into().unwrap());
    if !streaming {
        model.features.push("streaming_unsupported");
    }
    let thread = ThreadBuilder::new()
        .with_events(ConversationStream::new_test().with_turn("search"))
        .build()
        .unwrap();
    let mut query = ChatQuery::from(thread);
    query.tools.push(ToolDefinition {
        name: "search".to_owned(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object", "required": ["query"],
            "properties": {
                "query": {"type": "string"},
                "kinds": {"type": "array", "items": {"$ref": "#/$defs/Kind"}}
            },
            "$defs": {"Kind": {"type": "string", "enum": ["Function"]}}
        }),
    });
    let mut events = provider
        .chat_completion_stream(&model, query)
        .await
        .unwrap();
    let mut builder = EventBuilder::new();
    let mut requests = vec![];
    while let Some(event) = events.next().await {
        match event.unwrap() {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                if let Some(event) = builder.handle_flush(index, metadata).unwrap() {
                    assert!(event.metadata.is_empty());
                    requests.push(event.into_tool_call_request().unwrap().arguments);
                }
            }
            // Bookkeeping that carries no tool call arguments of its own.
            Event::Finished(_)
            | Event::KeepAlive
            | Event::Notice(_)
            | Event::ToolCallPending { .. }
            | Event::ToolCallPendingEnd { .. } => {}
            Event::Patch(_) => panic!("unexpected patch"),
        }
    }
    assert_eq!(endpoint.calls_async().await, 1);
    assert_eq!(requests, vec![
        json!({"query": "parse_document"})
            .as_object()
            .unwrap()
            .clone()
    ]);
}

#[tokio::test]
async fn openai_decodes_before_tool_dispatch() {
    provider_round_trip(ProviderId::Openai, OPENAI_CALL, true).await;
}

#[tokio::test]
async fn openrouter_decodes_before_tool_dispatch() {
    provider_round_trip(ProviderId::Openrouter, CHAT_CALL, true).await;
}

#[tokio::test]
async fn llamacpp_decodes_before_tool_dispatch() {
    provider_round_trip(ProviderId::Llamacpp, CHAT_CALL, true).await;
}

#[tokio::test]
async fn vllm_decodes_before_tool_dispatch() {
    provider_round_trip(ProviderId::Vllm, CHAT_CALL, true).await;
}

#[tokio::test]
async fn openai_non_streaming_decodes_before_tool_dispatch() {
    provider_round_trip(
        ProviderId::Openai,
        r#"{
        "id": "resp_1", "object": "response", "created_at": 0,
        "status": "completed", "model": "test", "error": null,
        "incomplete_details": null, "instructions": null, "metadata": {},
        "output": [{"type": "function_call", "id": "fc_1", "call_id": "call_1",
            "name": "search", "arguments": "{\"query\":\"parse_document\",\"kinds\":null}",
            "status": "completed"}],
        "parallel_tool_calls": true, "temperature": 1, "top_p": 1,
        "tool_choice": "auto", "tools": [], "usage": null,
        "reasoning": {}, "text": {"format": {"type": "text"}},
        "truncation": "disabled", "store": false
    }"#,
        false,
    )
    .await;
}

/// An optional property declared through a reference becomes nullable, and the
/// referenced definition's own optional properties decode too.
/// A union whose branches read a `null` differently keeps it: the second branch
/// requires `value` to be `null`.
#[tokio::test]
async fn references_decode_and_ambiguous_branches_keep_their_nulls() {
    let schema = json!({
        "type": "object",
        "properties": {
            "inline": {"type": "string"},
            "referenced": {"$ref": "#/$defs/Options"},
            "composed": {"anyOf": [
                {"type": "object", "properties": {"value": {"type": "string"}}},
                {"type": "object", "required": ["value"], "properties": {"value": {"type": "null"}}}
            ]}
        },
        "$defs": {"Options": {"type": "object", "properties": {"value": {"type": "string"}}}}
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"inline":null,"referenced":{"value":null},"composed":{"value":null}}"#
        )
        .await,
        json!({"referenced": {}, "composed": {"value": null}})
    );
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"inline":"x","referenced":null,"composed":null}"#
        )
        .await,
        json!({"inline": "x"})
    );
}

/// The provider schema wraps the optional reference with `null`, and keeps the
/// reference standing alone, as OpenAI's strict mode requires.
#[test]
fn an_optional_reference_is_sent_nullable() {
    let adapted = adapt(
        &json!({
            "type": "object",
            "properties": {"home": {"$ref": "#/$defs/Address", "description": "Where."}},
            "$defs": {"Address": {"type": "object", "properties": {"city": {"type": "string"}}}}
        }),
        openai::JSON_SCHEMA_DIALECT,
        SchemaSurface::Tool,
        Hints::Full,
    );

    assert!(adapted.strict);
    assert_eq!(
        adapted.schema["properties"]["home"],
        json!({
            "description": "Where.",
            "anyOf": [{"$ref": "#/$defs/Address"}, {"type": "null"}]
        })
    );
    assert_eq!(
        adapted.schema["$defs"]["Address"],
        json!({
            "type": "object",
            "properties": {"city": {"type": ["string", "null"]}},
            "required": ["city"],
            "additionalProperties": false
        })
    );
}

/// A reference whose definition accepts `null` keeps a `null` the model sends:
/// the value is one the source allows, not a placeholder.
#[tokio::test]
async fn a_reference_to_a_nullable_definition_keeps_its_null() {
    let schema = json!({
        "type": "object",
        "properties": {"note": {"$ref": "#/$defs/Note"}},
        "$defs": {"Note": {"type": ["string", "null"]}}
    });
    assert_eq!(
        assemble(&schema, true, r#"{"note":null}"#).await,
        json!({"note": null})
    );
}

/// A recursive definition decodes at every depth, and a definition shared by
/// two properties decodes under both.
/// The definition's name needs escaping in the pointer (`~1` for `/`).
#[tokio::test]
async fn recursive_and_shared_definitions_decode_at_every_use() {
    let schema = json!({
        "type": "object",
        "properties": {
            "root": {"$ref": "#/$defs/tree~1node"},
            "other": {"$ref": "#/$defs/tree~1node"}
        },
        "required": ["root", "other"],
        "$defs": {"tree/node": {
            "type": "object",
            "properties": {
                "label": {"type": "string"},
                "children": {"type": "array", "items": {"$ref": "#/$defs/tree~1node"}}
            },
            "required": ["children"]
        }}
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"root":{"label":null,"children":[{"label":"leaf","children":[{"label":null,"children":[]}]}]},"other":{"label":null,"children":[]}}"#
        )
        .await,
        json!({
            "root": {"children": [{"label": "leaf", "children": [{"children": []}]}]},
            "other": {"children": []}
        })
    );
}

/// A union of objects decodes the branch the value's keys belong to, whether
/// the source wrote it as `oneOf` or `anyOf`.
#[tokio::test]
async fn a_union_decodes_the_branch_its_keys_match() {
    let schema = json!({
        "type": "object",
        "properties": {"target": {"oneOf": [
            {"type": "object", "properties": {"path": {"type": "string"}, "line": {"type": "integer"}}, "required": ["path"]},
            {"type": "object", "properties": {"url": {"type": "string"}, "anchor": {"type": "string"}}, "required": ["url"]}
        ]}},
        "required": ["target"]
    });
    assert_eq!(
        assemble(&schema, true, r#"{"target":{"path":"a.rs","line":null}}"#).await,
        json!({"target": {"path": "a.rs"}})
    );
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"target":{"url":"https://x","anchor":null}}"#
        )
        .await,
        json!({"target": {"url": "https://x"}})
    );
}

/// An optional `enum` gains `null` in a form OpenAI accepts, and decodes it.
#[tokio::test]
async fn an_optional_enum_decodes_its_null() {
    let schema = json!({
        "type": "object",
        "properties": {"unit": {"type": "string", "enum": ["F", "C"]}}
    });
    let adapted = adapt(
        &schema,
        openai::JSON_SCHEMA_DIALECT,
        SchemaSurface::Tool,
        Hints::Full,
    );
    assert_eq!(
        adapted.schema["properties"]["unit"],
        json!({"anyOf": [{"type": "string", "enum": ["F", "C"]}, {"type": "null"}]})
    );
    assert_eq!(assemble(&schema, true, r#"{"unit":null}"#).await, json!({}));
}

#[tokio::test]
async fn nullable_object_preserves_null_but_decodes_its_properties() {
    let schema = json!({
        "type": "object", "properties": {
            "absent": {"anyOf": [
                {"type": "object", "properties": {"value": {"type": "string"}}}, {"type": "null"}
            ]},
            "present": {"anyOf": [
                {"type": "object", "properties": {"value": {"type": "string"}}}, {"type": "null"}
            ]}
        }
    });
    assert_eq!(
        assemble(&schema, true, r#"{"absent":null,"present":{"value":null}}"#).await,
        json!({"absent": null, "present": {}})
    );
}

/// A property merged in from `allOf` is an ordinary property of the strict
/// schema, so the `null` standing for its omission is decoded away.
#[tokio::test]
async fn strict_tool_decodes_properties_merged_from_all_of() {
    let schema = json!({
        "type": "object",
        "required": ["query"],
        "properties": {"query": {"type": "string"}},
        "allOf": [{"type": "object", "properties": {"limit": {"type": "integer"}}}]
    });
    assert_eq!(
        assemble(&schema, true, r#"{"query":"parse_document","limit":null}"#).await,
        json!({"query": "parse_document"})
    );
}

/// Neither union accepts `null`, so strict mode adds it to stand for omitting
/// the property, and it decodes away.
/// A union that declares its own `null` keeps it.
#[tokio::test]
async fn strict_tool_decodes_omitted_primitive_unions() {
    let schema = json!({
        "type": "object",
        "properties": {
            "price": {"oneOf": [{"type": "string"}, {"type": "number"}]},
            "label": {"anyOf": [{"type": "string"}, {"type": "integer"}]},
            "quantity": {"oneOf": [{"type": "string"}, {"type": "number"}]},
            "note": {"oneOf": [{"type": "string"}, {"type": "null"}]}
        }
    });
    assert_eq!(
        assemble(
            &schema,
            true,
            r#"{"price":null,"label":null,"quantity":"2","note":null}"#
        )
        .await,
        json!({"quantity": "2", "note": null})
    );
}

#[tokio::test]
async fn non_strict_tool_keeps_nulls() {
    let schema = json!({"type": "object", "properties": {"query": {"type": "string"}}});
    assert_eq!(
        assemble(&schema, false, r#"{"query":null}"#).await,
        json!({"query": null})
    );
}
