#[path = "auth_rejected_tests.rs"]
mod auth_rejected_tests;

#[path = "fold_tests.rs"]
mod fold_tests;

#[path = "latency_tests.rs"]
mod latency_tests;

#[path = "notice_tests.rs"]
mod notice_tests;

#[path = "parity_tests.rs"]
mod parity_tests;

#[path = "redeem_tests.rs"]
mod redeem_tests;

#[path = "subscription_request_tests.rs"]
mod subscription_request_tests;

#[path = "switchable_tests.rs"]
mod switchable_tests;

#[path = "test_support.rs"]
pub(crate) mod test_support;

#[path = "usage_limit_tests.rs"]
mod usage_limit_tests;

mod service_tier {
    use jp_config::{
        PartialAppConfig, assistant::tool_choice::ToolChoice, model::parameters::ServiceTier,
    };
    use jp_conversation::{ConversationStream, thread::Thread};
    use serde_json::json;

    use super::super::create_request;
    use crate::{
        model::ModelDetails,
        provider::ProviderId,
        query::{ChatQuery, Truncation},
    };

    fn request_tier(tier: Option<ServiceTier>) -> Option<serde_json::Value> {
        let mut events = ConversationStream::new_test().with_turn("test");
        let mut delta = PartialAppConfig::empty();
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

        let model = ModelDetails::empty((ProviderId::Openai, "gpt-5.6").try_into().unwrap());
        let (request, ..) = create_request(&model, query).unwrap();
        let request = serde_json::to_value(request).unwrap();

        request
            .get("service_tier")
            .cloned()
            .filter(|v| !v.is_null())
    }

    #[test]
    fn request_omits_the_tier_when_unset() {
        assert_eq!(request_tier(None), None);
    }

    /// `off` sends no field, leaving the project's own default in force.
    #[test]
    fn request_omits_the_tier_for_off() {
        assert_eq!(request_tier(Some(ServiceTier::Off)), None);
    }

    #[test]
    fn request_serializes_every_tier() {
        assert_eq!(request_tier(Some(ServiceTier::Flex)), Some(json!("flex")));
        // OpenAI spells the base rung `default`, not `standard`.
        assert_eq!(
            request_tier(Some(ServiceTier::Standard)),
            Some(json!("default"))
        );
        // `fast` is accepted as an alias, but `priority` is what the response
        // echoes for either spelling, so it is the one requests send.
        assert_eq!(
            request_tier(Some(ServiceTier::Priority)),
            Some(json!("priority"))
        );
    }
}

mod truncation {
    use jp_config::assistant::tool_choice::ToolChoice;
    use jp_conversation::{ConversationStream, thread::Thread};
    use serde_json::json;

    use super::super::create_request;
    use crate::{
        model::ModelDetails,
        provider::ProviderId,
        query::{ChatQuery, Truncation},
    };

    /// The value the built request sends in its `truncation` field.
    fn request_truncation(truncation: Truncation) -> Option<serde_json::Value> {
        let query = ChatQuery {
            thread: Thread {
                system_prompt: None,
                sections: vec![],
                attachments: vec![],
                events: ConversationStream::new_test().with_turn("test"),
            },
            tools: vec![],
            tool_choice: ToolChoice::Auto,
            truncation,
        };

        let model = ModelDetails::empty((ProviderId::Openai, "gpt-5.6").try_into().unwrap());
        let (request, ..) = create_request(&model, query).unwrap();

        serde_json::to_value(request)
            .unwrap()
            .get("truncation")
            .cloned()
    }

    /// A request that may be truncated lets the API drop input to fit, which
    /// keeps a long conversation answerable rather than failing it outright.
    #[test]
    fn an_allowed_request_asks_for_auto() {
        assert_eq!(request_truncation(Truncation::Allowed), Some(json!("auto")));
    }

    /// A caller that stores the answer as standing for its input needs the
    /// request rejected rather than silently shortened: `auto` drops items from
    /// the middle of the conversation and answers anyway, which reads as an
    /// ordinary success.
    #[test]
    fn a_forbidden_request_asks_for_disabled() {
        assert_eq!(
            request_truncation(Truncation::Forbidden),
            Some(json!("disabled"))
        );
    }
}

mod structured_output {
    use futures::{StreamExt as _, executor::block_on_stream, stream};
    use jp_config::assistant::tool_choice::ToolChoice;
    use jp_conversation::{ConversationStream, event::ChatRequest, thread::Thread};
    use serde_json::{Value, json};

    use super::super::create_request;
    use crate::{
        event::Event,
        event_builder::structured_data,
        model::ModelDetails,
        provider::ProviderId,
        query::{ChatQuery, Truncation},
    };

    /// A query asking for an answer matching `schema`.
    fn query_for(schema: Value) -> ChatQuery {
        let events = ConversationStream::new_test().with_turn(ChatRequest {
            content: "Extract".into(),
            schema: Some(serde_json::from_value(schema).unwrap()),
            author: None,
        });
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

    fn model() -> ModelDetails {
        ModelDetails::empty((ProviderId::Openai, "gpt-5.6").try_into().unwrap())
    }

    /// The `text.format` a request for `schema` sends.
    fn format_for(schema: Value) -> Value {
        let (request, ..) = create_request(&model(), query_for(schema)).unwrap();

        serde_json::to_value(request).unwrap()["text"]["format"].clone()
    }

    /// Strict mode makes the optional `tags` required and nullable; the `null`
    /// the model sends for it is decoded away, so the answer matches the schema
    /// the user gave.
    #[test]
    fn an_optional_field_left_out_of_the_answer_is_omitted() {
        let (.., decoders) = create_request(
            &model(),
            query_for(json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["title"]
            })),
        )
        .unwrap();

        let events = block_on_stream(
            decoders.attach(
                stream::iter(vec![
                    Ok(Event::structured(0, r#"{"title":"x","tags":null}"#)),
                    Ok(Event::flush(0)),
                ])
                .boxed(),
            ),
        )
        .map(Result::unwrap)
        .collect();

        assert_eq!(structured_data(events), Some(json!({ "title": "x" })));
    }

    /// Strict mode would close `meta` and leave the model only `{}` for it.
    #[test]
    fn a_free_form_object_sends_the_schema_unstrict() {
        let format = format_for(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "meta": { "type": "object" }
            },
            "required": ["name"]
        }));

        assert_eq!(
            format,
            json!({
                "type": "json_schema",
                "name": "structured_output",
                "description": "Structured output",
                "strict": false,
                "schema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "meta": { "type": "object" }
                    },
                    "required": ["name"]
                }
            })
        );
    }

    /// For structured output the root is the answer itself, so an open root
    /// counts too.
    #[test]
    fn a_root_allowing_additional_properties_sends_the_schema_unstrict() {
        let format = format_for(json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "additionalProperties": { "type": "string" }
        }));

        assert_eq!(format["strict"], json!(false));
        assert_eq!(
            format["schema"],
            json!({
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "additionalProperties": { "type": "string" }
            })
        );
    }

    /// The root's `allOf` branch carries a free-form object.
    /// Strict mode would close it, and flattening the branch would drop it
    /// altogether.
    #[test]
    fn a_free_form_object_in_a_root_all_of_sends_the_schema_unstrict() {
        let schema = json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{
                "type": "object",
                "properties": { "body": { "type": "object" } }
            }]
        });

        let format = format_for(schema.clone());

        assert_eq!(format["strict"], json!(false));
        assert_eq!(format["schema"], schema);
    }

    #[test]
    fn a_conflicting_all_of_sends_the_schema_unstrict() {
        let schema = json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{
                "type": "object",
                "properties": { "id": { "type": "integer" } }
            }]
        });

        let format = format_for(schema.clone());

        assert_eq!(format["strict"], json!(false));
        assert_eq!(format["schema"], schema);
    }

    /// Strict mode accepts `anyOf` but not `oneOf`.
    /// An integer matches both branches, so `anyOf` also accepts what `oneOf`
    /// rejects; the answer stays strict, and the hint carries the rule.
    #[test]
    fn an_overlapping_one_of_is_sent_as_any_of_with_a_hint() {
        let format = format_for(json!({
            "type": "object",
            "properties": {
                "price": { "oneOf": [{ "type": "number" }, { "type": "integer" }] }
            },
            "required": ["price"]
        }));

        assert_eq!(format["strict"], json!(true));
        assert_eq!(
            format["schema"]["properties"]["price"],
            json!({
                "anyOf": [{ "type": "number" }, { "type": "integer" }],
                "description": "Exactly one of the `anyOf` alternatives must match."
            })
        );
    }

    /// No value is both a string and a number, so `anyOf` accepts the same
    /// values as `oneOf`.
    #[test]
    fn a_disjoint_one_of_is_sent_as_any_of() {
        let format = format_for(json!({
            "type": "object",
            "properties": {
                "price": { "oneOf": [{ "type": "string" }, { "type": "number" }] }
            },
            "required": ["price"]
        }));

        assert_eq!(format["strict"], json!(true));
        assert_eq!(
            format["schema"],
            json!({
                "type": "object",
                "properties": {
                    "price": { "anyOf": [{ "type": "string" }, { "type": "number" }] }
                },
                "required": ["price"],
                "additionalProperties": false
            })
        );
    }

    #[test]
    fn a_fixed_shape_stays_strict() {
        let format = format_for(json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        }));

        assert_eq!(format["strict"], json!(true));
        assert_eq!(
            format["schema"],
            json!({
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"],
                "additionalProperties": false
            })
        );
    }
}

mod make_schema_nullable {
    use serde_json::json;

    use crate::schema::strict::make_schema_nullable;

    #[test]
    fn primitive_string_extends_type_array() {
        let mut schema = json!({ "type": "string" });

        make_schema_nullable(&mut schema);

        assert_eq!(schema, json!({ "type": ["string", "null"] }));
    }

    #[test]
    fn primitive_integer_extends_type_array() {
        let mut schema = json!({ "type": "integer", "description": "age" });

        make_schema_nullable(&mut schema);

        assert_eq!(
            schema,
            json!({ "type": ["integer", "null"], "description": "age" })
        );
    }

    #[test]
    fn array_uses_anyof_and_keeps_items_with_type() {
        // OpenAI's strict validator rejects `{type: ["array", "null"],
        // items: ...}` because `items` becomes orphaned from the array
        // variant of the type union. Use `anyOf` to keep `items` paired
        // with `type: array`.
        let mut schema = json!({
            "type": "array",
            "items": { "type": "string" }
        });

        make_schema_nullable(&mut schema);

        assert_eq!(
            schema,
            json!({
                "anyOf": [
                    { "type": "array", "items": { "type": "string" } },
                    { "type": "null" }
                ]
            })
        );
    }

    #[test]
    fn array_lifts_description_to_outer_wrapper() {
        let mut schema = json!({
            "type": "array",
            "items": { "type": "string" },
            "description": "list of paths"
        });

        make_schema_nullable(&mut schema);

        assert_eq!(
            schema,
            json!({
                "anyOf": [
                    { "type": "array", "items": { "type": "string" } },
                    { "type": "null" }
                ],
                "description": "list of paths"
            })
        );
    }

    #[test]
    fn object_uses_anyof_and_keeps_properties_with_type() {
        // Same rationale as nullable arrays: lifting `properties` out of
        // the type union via `anyOf` keeps them paired with `type: object`.
        let mut schema = json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        });

        make_schema_nullable(&mut schema);

        assert_eq!(
            schema,
            json!({
                "anyOf": [
                    {
                        "type": "object",
                        "properties": { "name": { "type": "string" } },
                        "required": ["name"]
                    },
                    { "type": "null" }
                ]
            })
        );
    }

    #[test]
    fn already_nullable_string_is_unchanged() {
        let mut schema = json!({ "type": ["string", "null"] });

        make_schema_nullable(&mut schema);

        assert_eq!(schema, json!({ "type": ["string", "null"] }));
    }

    #[test]
    fn already_anyof_nullable_array_is_unchanged() {
        // Idempotent: a schema that's already been made nullable via
        // anyOf shouldn't be re-wrapped.
        let mut schema = json!({
            "anyOf": [
                { "type": "array", "items": { "type": "string" } },
                { "type": "null" }
            ]
        });
        let original = schema.clone();

        make_schema_nullable(&mut schema);

        assert_eq!(schema, original);
    }
}

mod parameters_with_decoding {
    use serde_json::{Map, Value, json};

    use crate::{
        provider::openai::JSON_SCHEMA_DIALECT,
        schema::{Hints, SchemaSurface, adapt},
    };

    /// The parameters schema a tool sends in strict mode.
    fn parameters_with_decoding(parameters: &Value) -> Map<String, Value> {
        let adapted = adapt(
            parameters,
            JSON_SCHEMA_DIALECT,
            SchemaSurface::Tool,
            Hints::Full,
        );
        assert!(adapted.strict);
        adapted.schema
    }

    /// Regression for the `crate_search_items.kinds` schema rejected by
    /// OpenAI's strict validator with "array schema missing items" when the
    /// parameter is encoded as `{type: ["array", "null"], items: ...}`.
    #[test]
    fn nullable_array_parameter_renders_as_anyof() {
        let schema = parameters_with_decoding(&json!({
            "type": "object",
            "properties": {
                "crate_name": { "type": "string" },
                "kinds": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["crate_name"]
        }));

        let kinds = &schema["properties"]["kinds"];
        assert!(
            kinds.get("anyOf").is_some(),
            "nullable array must use anyOf form, got: {kinds}"
        );
        assert_eq!(
            kinds["anyOf"],
            json!([
                { "type": "array", "items": { "type": "string" } },
                { "type": "null" }
            ])
        );
        // Strict mode still requires every property in `required`.
        assert_eq!(schema["required"], json!(["crate_name", "kinds"]));
    }

    #[test]
    fn nullable_primitive_parameter_keeps_type_array_form() {
        let schema = parameters_with_decoding(&json!({
            "type": "object",
            "properties": { "label": { "type": "string" } },
            "required": []
        }));

        assert_eq!(
            schema["properties"]["label"]["type"],
            json!(["string", "null"])
        );
    }

    #[test]
    fn required_array_parameter_is_not_wrapped() {
        let schema = parameters_with_decoding(&json!({
            "type": "object",
            "properties": {
                "paths": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["paths"]
        }));

        let paths = &schema["properties"]["paths"];
        assert_eq!(paths["type"], json!("array"));
        assert_eq!(paths["items"], json!({ "type": "string" }));
        assert!(paths.get("anyOf").is_none());
    }

    #[test]
    fn array_enum_keeps_complete_array_values() {
        let schema = parameters_with_decoding(&json!({
            "type": "object",
            "properties": {
                "tags": {
                    "type": "array",
                    "enum": [["projects/jp"], ["task", "idea"]],
                    "items": { "type": "string" }
                }
            },
            "required": ["tags"]
        }));

        assert_eq!(
            schema["properties"]["tags"],
            json!({
                "type": "array",
                "enum": [["projects/jp"], ["task", "idea"]],
                "items": { "type": "string" }
            })
        );
    }

    /// References and their definitions are supported natively, so they reach
    /// the API intact.
    #[test]
    fn references_and_definitions_are_preserved() {
        let schema = parameters_with_decoding(&json!({
            "type": "object",
            "properties": { "kinds": {
                "type": "array",
                "items": { "$ref": "#/$defs/EntryType" }
            } },
            "required": ["kinds"],
            "$defs": {
                "EntryType": { "type": "string", "enum": ["Enum", "Method"] }
            }
        }));

        assert_eq!(
            schema["properties"]["kinds"]["items"],
            json!({ "$ref": "#/$defs/EntryType" })
        );
        assert_eq!(
            schema["$defs"]["EntryType"],
            json!({ "type": "string", "enum": ["Enum", "Method"] })
        );
    }
}

mod convert_tools {
    use jp_tool::{ToolDefinition, ToolDocs};
    use serde_json::json;

    use super::super::{JSON_SCHEMA_DIALECT, convert_tools};

    /// One converted tool, as it goes on the wire.
    fn converted(parameters: serde_json::Value) -> serde_json::Value {
        let dialect = JSON_SCHEMA_DIALECT;
        let (tools, _) = convert_tools(
            vec![ToolDefinition {
                name: "store".to_owned(),
                docs: ToolDocs::default(),
                parameters,
            }],
            dialect,
        );

        serde_json::to_value(tools.first().expect("one tool")).expect("serializable tool")
    }

    /// A constraint OpenAI's strict subset lacks goes as a hint, and a tool's
    /// long one is named without its value.
    #[test]
    fn a_long_tool_hint_is_named_without_its_value() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "not": { "enum": ["reserved-key-one", "reserved-key-two", "reserved-key-three", "reserved-key-four", "reserved-key-five"] }
                }
            },
            "required": ["key"]
        }));

        assert_eq!(
            tool["parameters"]["properties"]["key"]["description"],
            json!("{not}")
        );
    }

    /// OpenAI's strict subset requires a type on every property, and a
    /// free-form parameter has none.
    /// The tool goes unstrict so the parameter reaches the API as the server
    /// declared it; sending it strict gets the whole request rejected, taking
    /// every other tool in the query with it.
    #[test]
    fn a_free_form_parameter_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "key": { "type": "string" },
                "value": { "description": "Any JSON value." }
            }
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["properties"]["value"],
            json!({ "description": "Any JSON value." })
        );
    }

    /// The subset applies at every depth, so the walk has to reach an item
    /// schema too.
    #[test]
    fn a_free_form_array_item_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "values": { "type": "array", "items": { "description": "Any JSON value." } }
            }
        }));

        assert_eq!(tool["strict"], json!(false));
    }

    /// An object parameter that declares no properties accepts any keys, and
    /// the strict subset has no way to say so: closing it leaves the model only
    /// `{}`, and OpenAI rejects the whole request besides.
    #[test]
    fn a_free_form_object_parameter_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" },
                "body": { "type": "object", "description": "The request body." }
            },
            "required": ["url", "body"]
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["properties"]["body"],
            json!({ "type": "object", "description": "The request body." })
        );
    }

    /// An empty `properties` map declares no keys, the same as omitting it.
    #[test]
    fn an_object_parameter_with_empty_properties_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "body": { "type": "object", "properties": {} }
            },
            "required": ["body"]
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["properties"]["body"],
            json!({ "type": "object", "properties": {} })
        );
    }

    /// A map type admits keys beyond the declared ones.
    /// Strict mode would overwrite `additionalProperties` with `false` and drop
    /// them.
    #[test]
    fn an_object_parameter_allowing_additional_properties_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "headers": {
                    "type": "object",
                    "properties": { "host": { "type": "string" } },
                    "additionalProperties": { "type": "string" }
                }
            },
            "required": ["headers"]
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["properties"]["headers"],
            json!({
                "type": "object",
                "properties": { "host": { "type": "string" } },
                "additionalProperties": { "type": "string" }
            })
        );
    }

    /// An MCP tool whose arguments are a map type takes keys beyond the
    /// declared ones.
    /// The value schema for those keys reaches the API intact.
    #[test]
    fn a_root_allowing_additional_properties_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "additionalProperties": { "type": "string" }
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["additionalProperties"],
            json!({ "type": "string" })
        );
    }

    /// A tool unstrict for a nested open object keeps the root closed when its
    /// source says so.
    #[test]
    fn an_unstrict_tool_keeps_a_closed_root_closed() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "body": { "type": "object" } },
            "additionalProperties": false
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(tool["parameters"]["additionalProperties"], json!(false));
    }

    /// One schema cannot hold two different definitions of `id`, and the strict
    /// subset cannot keep the `allOf`, so the tool goes unstrict as declared.
    #[test]
    fn a_conflicting_all_of_entry_drops_strict_mode() {
        let all_of = json!([{
            "type": "object",
            "properties": { "id": { "type": "integer" } }
        }]);
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": all_of
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(tool["parameters"]["allOf"], all_of);
    }

    /// An entry that refers back to its holder has no finite flattening.
    #[test]
    fn a_self_referencing_all_of_entry_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{ "$ref": "#" }]
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(tool["parameters"]["allOf"], json!([{ "$ref": "#" }]));
    }

    /// `Optional[dict]` in Pydantic: the free-form object sits inside `anyOf`.
    #[test]
    fn a_nullable_free_form_object_parameter_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "meta": { "anyOf": [{ "type": "object" }, { "type": "null" }] }
            }
        }));

        assert_eq!(tool["strict"], json!(false));
        assert_eq!(
            tool["parameters"]["properties"]["meta"],
            json!({ "anyOf": [{ "type": "object" }, { "type": "null" }] })
        );
    }

    /// Strict mode accepts `anyOf` but rejects `oneOf` at any depth, failing
    /// the whole request.
    /// The shape is the one a Moneybird MCP server declares for an invoice
    /// line's price.
    /// Its branches cannot both match, so it goes as `anyOf`, and being
    /// optional, gains the `null` that stands for omitting it.
    #[test]
    fn a_nested_disjoint_one_of_is_sent_as_any_of() {
        let price = json!({ "oneOf": [{ "type": "string" }, { "type": "number" }] });
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "invoice": {
                    "anyOf": [
                        {
                            "type": "object",
                            "properties": {
                                "details": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": { "price": price }
                                    }
                                }
                            }
                        },
                        { "type": "null" }
                    ]
                }
            }
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["properties"]["invoice"]["anyOf"][0]["properties"]["details"]
                ["anyOf"][0]["items"]["properties"]["price"],
            json!({
                "anyOf": [{ "type": "string" }, { "type": "number" }, { "type": "null" }]
            })
        );
    }

    /// An integer matches both branches, so `anyOf` would accept a value
    /// `oneOf` rejects; the tool stays strict, and the hint carries the rule.
    #[test]
    fn an_overlapping_one_of_stays_strict_with_a_hint() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "price": { "oneOf": [{ "type": "number" }, { "type": "integer" }] }
            },
            "required": ["price"]
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["properties"]["price"],
            json!({
                "anyOf": [{ "type": "number" }, { "type": "integer" }],
                "description": "Exactly one of the `anyOf` alternatives must match."
            })
        );
    }

    /// One value can match two object schemas, so a `oneOf` with an object
    /// branch carries the hint too, and its object is closed like any other.
    #[test]
    fn a_one_of_with_an_object_branch_stays_strict_with_a_hint() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "price": {
                    "oneOf": [
                        { "type": "number" },
                        { "type": "object", "properties": { "note": { "type": "string" } } }
                    ]
                }
            },
            "required": ["price"]
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["properties"]["price"],
            json!({
                "anyOf": [
                    { "type": "number" },
                    {
                        "type": "object",
                        "properties": { "note": { "type": ["string", "null"] } },
                        "required": ["note"],
                        "additionalProperties": false
                    }
                ],
                "description": "Exactly one of the `anyOf` alternatives must match."
            })
        );
    }

    /// Merging the `allOf` lifts its `oneOf` to the root, where strict mode
    /// rejects a union of either kind.
    #[test]
    fn a_one_of_merged_into_the_root_drops_strict_mode() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "oneOf": [{ "type": "string" }, { "type": "number" }]
            }]
        }));

        assert_eq!(tool["strict"], json!(false));
    }

    /// A required union has no omission to stand in for.
    #[test]
    fn a_required_disjoint_one_of_is_not_made_nullable() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "price": { "oneOf": [{ "type": "string" }, { "type": "number" }] }
            },
            "required": ["price"]
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["properties"]["price"],
            json!({ "anyOf": [{ "type": "string" }, { "type": "number" }] })
        );
    }

    /// A conditional only narrows what its node accepts, so it goes as a hint
    /// and the tool stays strict; validation enforces it.
    #[test]
    fn a_conditional_in_a_definition_becomes_a_hint() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "$ref": "#/$defs/Id" } },
            "$defs": {
                "Id": {
                    "type": "string",
                    "if": { "minLength": 3 },
                    "then": { "pattern": "^x" }
                }
            }
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["$defs"]["Id"],
            json!({
                "type": "string",
                "description": "{if: {\"minLength\":3}, then: {\"pattern\":\"^x\"}}"
            })
        );
    }

    /// Merging the `allOf` carries the `not` into the holder, where it goes as
    /// a hint.
    #[test]
    fn a_not_inside_an_all_of_entry_becomes_a_hint() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "not": { "required": ["id"] }
            }]
        }));

        assert_eq!(tool["strict"], json!(true));
        assert_eq!(
            tool["parameters"]["description"],
            json!("{not: {\"required\":[\"id\"]}}")
        );
    }

    /// The rejected keywords only count where a schema keyword can be, not as
    /// parameter names.
    #[test]
    fn parameters_named_like_rejected_keywords_stay_strict() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "not": { "type": "boolean" },
                "if": { "type": "string" },
                "oneOf": { "type": "string" }
            }
        }));

        assert_eq!(tool["strict"], json!(true));
    }

    /// `Optional[Model]` in Pydantic: the wrapper has no `type` of its own, but
    /// every branch is typed and closed, so the tool stays strict.
    #[test]
    fn a_nullable_object_with_declared_properties_stays_strict() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "meta": {
                    "anyOf": [
                        { "type": "object", "properties": { "id": { "type": "string" } } },
                        { "type": "null" }
                    ]
                }
            }
        }));

        assert_eq!(tool["strict"], json!(true));
    }

    #[test]
    fn a_nested_object_with_declared_properties_stays_strict() {
        let tool = converted(json!({
            "type": "object",
            "properties": {
                "body": {
                    "type": "object",
                    "properties": { "id": { "type": "string" } }
                }
            },
            "required": ["body"]
        }));

        assert_eq!(tool["strict"], json!(true));
        // `id` was optional, so strict mode requires it and makes it nullable.
        assert_eq!(
            tool["parameters"]["properties"]["body"],
            json!({
                "type": "object",
                "properties": { "id": { "type": ["string", "null"] } },
                "required": ["id"],
                "additionalProperties": false
            })
        );
    }

    #[test]
    fn a_fully_typed_schema_stays_strict() {
        let tool = converted(json!({
            "type": "object",
            "properties": { "key": { "type": "string" } }
        }));

        assert_eq!(tool["strict"], json!(true));
    }
}

mod ensure_strict_schema {
    use serde_json::{Value, json};

    use crate::{
        provider::openai::json_schema::STRICT_SUBSET,
        schema::{Hints, strict::ensure_strict_schema},
    };

    /// Helper to call `ensure_strict_schema` on a JSON value and return it.
    /// Lets test fixtures stay in their natural `json!({...})` form.
    fn run(mut schema: Value) -> Value {
        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);
        schema
    }

    #[test]
    fn no_required_adds_all_properties() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "age": { "type": "integer" }
            }
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        assert_eq!(schema["additionalProperties"], json!(false));
        assert_eq!(schema["required"], json!(["name", "age"]));
        // Both were newly required, so both become nullable.
        assert_eq!(
            schema["properties"]["name"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(
            schema["properties"]["age"]["type"],
            json!(["integer", "null"])
        );
    }

    #[test]
    fn partial_required_expanded_and_optional_made_nullable() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "old": { "type": "string" },
                "new": { "type": "string" },
                "paths": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["old", "new"]
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        assert_eq!(schema["required"], json!(["old", "new", "paths"]));
        // old and new were already required, types unchanged.
        assert_eq!(schema["properties"]["old"]["type"], json!("string"));
        assert_eq!(schema["properties"]["new"]["type"], json!("string"));
        // paths was optional and is an array — nullability is encoded as
        // anyOf so that `items` stays paired with `type: array`.
        assert_eq!(
            schema["properties"]["paths"],
            json!({
                "anyOf": [
                    { "type": "array", "items": { "type": "string" } },
                    { "type": "null" }
                ]
            })
        );
    }

    #[test]
    fn nullable_object_property_uses_anyof() {
        // Latent twin of the nullable-array bug: a `{type: ["object",
        // "null"], properties: ...}` shape would orphan `properties`
        // for OpenAI's strict validator the same way `items` gets
        // orphaned for arrays. The inner object variant must also get
        // the full strict treatment (additionalProperties, required).
        let mut schema = json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "meta": {
                    "type": "object",
                    "properties": {
                        "author": { "type": "string" }
                    }
                }
            },
            "required": ["id"]
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        let meta = &schema["properties"]["meta"];
        let variants = meta["anyOf"].as_array().expect("anyOf array");
        assert_eq!(variants.len(), 2);
        // Inner object variant gets strict treatment via the recursion.
        assert_eq!(variants[0]["type"], json!("object"));
        assert_eq!(variants[0]["additionalProperties"], json!(false));
        assert_eq!(variants[0]["required"], json!(["author"]));
        // The inner object's `author` was newly required, so it's nullable.
        assert_eq!(
            variants[0]["properties"]["author"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(variants[1], json!({ "type": "null" }));
    }

    #[test]
    fn nested_object_in_properties_gets_strict_treatment() {
        // A non-nullable nested object inside `properties` must still
        // get `additionalProperties: false` and an expanded `required`
        // list. The recursion has to descend into each property value,
        // not just stop at the `properties` dict.
        let mut schema = json!({
            "type": "object",
            "properties": {
                "inner": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "string" },
                        "y": { "type": "integer" }
                    },
                    "required": ["x"]
                }
            },
            "required": ["inner"]
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        let inner = &schema["properties"]["inner"];
        assert_eq!(inner["additionalProperties"], json!(false));
        assert_eq!(inner["required"], json!(["x", "y"]));
        // `x` was already required, stays as-is.
        assert_eq!(inner["properties"]["x"]["type"], json!("string"));
        // `y` was newly required, becomes nullable.
        assert_eq!(inner["properties"]["y"]["type"], json!(["integer", "null"]));
    }

    #[test]
    fn already_nullable_not_doubled() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "value": { "type": ["string", "null"] }
            }
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        // Should not add a second "null".
        assert_eq!(
            schema["properties"]["value"]["type"],
            json!(["string", "null"])
        );
    }

    #[test]
    fn nested_object_in_array_items() {
        let mut schema = json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "a": { "type": "string" },
                    "b": { "type": "integer" }
                },
                "required": ["a"]
            }
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        let items = &schema["items"];
        assert_eq!(items["required"], json!(["a", "b"]));
        assert_eq!(items["properties"]["a"]["type"], json!("string"));
        assert_eq!(items["properties"]["b"]["type"], json!(["integer", "null"]));
    }

    #[test]
    fn all_required_stays_unchanged() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "x": { "type": "string" },
                "y": { "type": "string" }
            },
            "required": ["x", "y"]
        });

        ensure_strict_schema(&mut schema, &STRICT_SUBSET, Hints::Full);

        assert_eq!(schema["required"], json!(["x", "y"]));
        // Both were already required, types stay as-is.
        assert_eq!(schema["properties"]["x"]["type"], json!("string"));
        assert_eq!(schema["properties"]["y"]["type"], json!("string"));
    }

    // ----- Tests below originally targeted the standalone
    // ----- `transform_schema` function for structured outputs. They now
    // ----- exercise the same merged `ensure_strict_schema` function
    // ----- through the `run()` helper.

    #[test]
    fn additional_properties_false_forced_on_objects() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" }
            }
        }));

        assert_eq!(out["additionalProperties"], json!(false));
    }

    #[test]
    fn additional_properties_true_overridden_to_false() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" }
            },
            "additionalProperties": true
        }));

        assert_eq!(out["additionalProperties"], json!(false));
    }

    #[test]
    fn existing_required_expanded_with_nullable_optionals() {
        // OpenAI strict mode requires all properties in `required`,
        // but the docs explicitly say optional fields are emulated
        // via a union with null. We preserve the user's intent by
        // making previously-optional fields nullable rather than
        // silently demanding the model emit a value for them.
        let out = run(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "age": { "type": "integer" }
            },
            "required": ["name"]
        }));

        assert_eq!(out["required"], json!(["name", "age"]));
        // `name` was already required, type unchanged.
        assert_eq!(out["properties"]["name"]["type"], json!("string"));
        // `age` was newly required, made nullable so the model can
        // emit null to omit it.
        assert_eq!(out["properties"]["age"]["type"], json!(["integer", "null"]));
    }

    // Note: a non-required nested object test is covered above by
    // `nested_object_in_properties_gets_strict_treatment`, which marks
    // `inner` as required so the strict treatment lands at the
    // expected level rather than inside an `anyOf` wrapper.

    #[test]
    fn defs_recursively_processed() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "step": { "$ref": "#/$defs/Step" }
            },
            "$defs": {
                "Step": {
                    "type": "object",
                    "properties": {
                        "explanation": { "type": "string" }
                    }
                }
            }
        }));

        // $defs is kept (OpenAI supports it natively).
        let step_def = &out["$defs"]["Step"];
        assert_eq!(step_def["additionalProperties"], json!(false));
        assert_eq!(step_def["required"], json!(["explanation"]));
    }

    /// `step` is required so it is not wrapped with `null`, which
    /// `an_optional_reference_is_sent_nullable` covers.
    #[test]
    fn standalone_ref_kept_as_is() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "step": { "$ref": "#/$defs/Step" }
            },
            "required": ["step"],
            "$defs": {
                "Step": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" }
                    }
                }
            }
        }));

        // Standalone $ref should stay.
        assert_eq!(out["properties"]["step"]["$ref"], "#/$defs/Step");
    }

    #[test]
    fn ref_with_siblings_unraveled() {
        // `required: ["name"]` on the Person def keeps the test
        // focused on $ref unraveling — without it, `name` would also
        // be made nullable, which is correct but tangential to this
        // test's purpose.
        let out = run(json!({
            "type": "object",
            "properties": {
                "person": {
                    "$ref": "#/$defs/Person",
                    "description": "The main person"
                }
            },
            "required": ["person"],
            "$defs": {
                "Person": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" }
                    },
                    "required": ["name"]
                }
            }
        }));

        let person = &out["properties"]["person"];
        // $ref should be removed, definition inlined.
        assert!(person.get("$ref").is_none());
        assert_eq!(person["type"], "object");
        assert_eq!(person["description"], "The main person");
        assert_eq!(person["properties"]["name"]["type"], "string");
        // Inlined object should also get strict treatment.
        assert_eq!(person["additionalProperties"], json!(false));
    }

    #[test]
    fn anyof_variants_processed() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "item": {
                    "anyOf": [
                        {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" }
                            }
                        },
                        { "type": "string" }
                    ]
                }
            }
        }));

        let variants = out["properties"]["item"]["anyOf"].as_array().unwrap();
        let obj_variant = &variants[0];
        assert_eq!(obj_variant["additionalProperties"], json!(false));
        assert_eq!(obj_variant["required"], json!(["name"]));
    }

    #[test]
    fn allof_single_element_merged() {
        let out = run(json!({
            "allOf": [{
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                }
            }]
        }));

        assert!(out.get("allOf").is_none());
        assert_eq!(out["type"], "object");
        assert_eq!(out["additionalProperties"], json!(false));
        assert_eq!(out["required"], json!(["name"]));
    }

    #[test]
    fn allof_multiple_elements_merged() {
        let out = run(json!({
            "allOf": [
                {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" }
                    }
                },
                {
                    "description": "Extra info"
                }
            ]
        }));

        assert!(out.get("allOf").is_none());
        assert_eq!(out["type"], "object");
        assert_eq!(out["description"], "Extra info");
    }

    /// The holder and its `allOf` entry both declare properties; the strict
    /// schema carries all of them, and optionality follows the merged
    /// `required`.
    #[test]
    fn allof_merges_properties_with_the_holder() {
        let out = run(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "required": ["id"],
            "allOf": [{
                "type": "object",
                "properties": { "name": { "type": "string" } }
            }]
        }));

        assert_eq!(
            out,
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": ["string", "null"] }
                },
                "required": ["id", "name"],
                "additionalProperties": false
            })
        );
    }

    /// An entry that is a reference merges the definition it points to.
    #[test]
    fn allof_reads_an_entry_through_its_reference() {
        let out = run(json!({
            "type": "object",
            "properties": { "id": { "type": "string" } },
            "allOf": [{ "$ref": "#/$defs/Base" }],
            "$defs": {
                "Base": {
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"]
                }
            }
        }));

        assert_eq!(
            out,
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": ["string", "null"] },
                    "name": { "type": "string" }
                },
                "required": ["id", "name"],
                "additionalProperties": false,
                "$defs": {
                    "Base": {
                        "type": "object",
                        "properties": { "name": { "type": "string" } },
                        "required": ["name"],
                        "additionalProperties": false
                    }
                }
            })
        );
    }

    #[test]
    fn null_default_stripped() {
        let out = run(json!({
            "type": "string",
            "default": null
        }));

        assert!(out.get("default").is_none());
    }

    #[test]
    fn non_null_default_preserved() {
        let out = run(json!({
            "type": "string",
            "default": "hello"
        }));

        assert_eq!(out["default"], "hello");
    }

    #[test]
    fn const_preserved_unchanged() {
        let out = run(json!({
            "type": "string",
            "const": "tool_call.my_tool.call_123"
        }));

        assert_eq!(out["const"], "tool_call.my_tool.call_123");
    }

    #[test]
    fn array_items_recursively_processed() {
        let out = run(json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer" }
                }
            }
        }));

        let items = &out["items"];
        assert_eq!(items["additionalProperties"], json!(false));
        assert_eq!(items["required"], json!(["id"]));
    }

    /// The inquiry schema should get strict treatment.
    #[test]
    fn inquiry_schema_transforms_correctly() {
        let out = run(json!({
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
            "required": ["inquiry_id", "answer"],
            "additionalProperties": false
        }));

        // const should be preserved (OpenAI supports it).
        assert_eq!(
            out["properties"]["inquiry_id"]["const"],
            "tool_call.fs_modify_file.call_a3b7c9d1"
        );
        assert_eq!(out["additionalProperties"], json!(false));
        assert_eq!(out["required"], json!(["inquiry_id", "answer"]));
    }

    /// The `title_schema` should get strict treatment applied.
    #[test]
    fn title_schema_gets_strict_treatment() {
        let mut input = Value::Object(crate::title::title_schema(3));
        ensure_strict_schema(&mut input, &STRICT_SUBSET, Hints::Full);

        assert_eq!(input["additionalProperties"], json!(false));
        assert_eq!(input["required"], json!(["titles"]));

        let titles = &input["properties"]["titles"];
        let items = &titles["items"];
        assert_eq!(items["type"], "string");
    }

    /// Docs example: definitions with $ref.
    /// Verbatim from
    /// <https://platform.openai.com/docs/guides/structured-outputs>.
    #[test]
    fn definitions_example_from_docs() {
        let out = run(json!({
            "type": "object",
            "properties": {
                "steps": {
                    "type": "array",
                    "items": { "$ref": "#/$defs/step" }
                },
                "final_answer": { "type": "string" }
            },
            "$defs": {
                "step": {
                    "type": "object",
                    "properties": {
                        "explanation": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["explanation", "output"],
                    "additionalProperties": false
                }
            },
            "required": ["steps", "final_answer"],
            "additionalProperties": false
        }));

        // Root object: all properties required.
        assert_eq!(out["required"], json!(["steps", "final_answer"]));

        // $defs preserved, step def gets required added.
        let step_def = &out["$defs"]["step"];
        assert_eq!(step_def["required"], json!(["explanation", "output"]));
        assert_eq!(step_def["additionalProperties"], json!(false));

        // $ref stays as-is (standalone, no siblings).
        assert_eq!(out["properties"]["steps"]["items"]["$ref"], "#/$defs/step");
    }
}

mod map_model {
    use chrono::{TimeZone as _, Utc};

    use super::super::{
        EXPLICIT_PROMPT_CACHING, ModelResponse, PERSISTED_REASONING, REASONING_PRO_MODE,
        STREAMING_UNSUPPORTED, TEMP_REQUIRES_NO_REASONING, is_api_only, map_model,
        models::MODEL_OVERRIDES, subscription_models,
    };
    use crate::model::{ModelDeprecation, ReasoningDetails};

    fn model(id: &str) -> ModelResponse {
        ModelResponse {
            id: id.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 4, 23, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        }
    }

    /// No endpoint enumerates a plan's models, so this is exactly what a
    /// subscription credential lists.
    #[test]
    fn subscription_lists_the_models_the_catalog_marks_as_served() {
        assert_eq!(subscription_models().collect::<Vec<_>>(), vec![
            "gpt-6.3-astra",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6-astra",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-5.5",
            "gpt-5.3-codex-spark",
        ]);
    }

    #[test]
    fn model_override_ids_are_unique() {
        assert_eq!(MODEL_OVERRIDES.duplicate_id(), None);
    }

    /// The models listed as `Some(false)` omit `structured_outputs` from their
    /// OpenAI model pages, and every other model lists it.
    /// GPT-5.3 Codex Spark is served only by subscriptions and has no API model
    /// page, so its support is unknown.
    #[test]
    fn structured_output_matches_the_published_model_pages() {
        let exceptions = MODEL_OVERRIDES
            .values()
            .filter(|details| details.structured_output != Some(true))
            .map(|details| (details.id.name.as_ref(), details.structured_output))
            .collect::<Vec<_>>();

        assert_eq!(exceptions, vec![
            ("gpt-5.4-pro", Some(false)),
            ("gpt-5.3-codex-spark", None),
            ("gpt-5.2-pro", Some(false)),
            ("o3-deep-research", Some(false)),
            ("o4-mini-deep-research", Some(false)),
        ]);
    }

    /// An alias resolves to its entry but keeps the id the caller named.
    #[test]
    fn an_alias_reports_the_requested_id() {
        let details = map_model(model("gpt-5.6")).unwrap();

        assert_eq!(details.id.name.to_string(), "gpt-5.6");
        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Sol"));
    }

    #[test]
    fn a_fine_tuned_model_inherits_its_base_model_details() {
        let details = map_model(model("ft:gpt-4.1-2025-04-14:acme::abc123")).unwrap();

        assert_eq!(
            details.id.name.to_string(),
            "ft:gpt-4.1-2025-04-14:acme::abc123"
        );
        assert_eq!(details.display_name, None);
        assert_eq!(details.context_window, Some(1_047_576));
        assert_eq!(details.reasoning, Some(ReasoningDetails::unsupported()));
    }

    #[test]
    fn a_fine_tune_of_an_uncataloged_model_maps_to_empty_details() {
        let details = map_model(model("ft:gpt-3.5-turbo-0125:acme::abc123")).unwrap();

        assert_eq!(details.reasoning, None);
        assert_eq!(details.context_window, None);
    }

    /// Only a model the catalog marks API-only is refused; an unknown one may
    /// be served by a plan newer than this binary.
    #[test]
    fn only_cataloged_api_only_models_are_api_only() {
        assert!(is_api_only("gpt-5.5-pro"));
        assert!(!is_api_only("gpt-6-luna"));
        assert!(!is_api_only("gpt-9-unreleased"));
    }

    #[test]
    fn gpt_6_3_astra_uses_latest_metadata() {
        let details = map_model(model("gpt-6.3-astra")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6.3 Astra"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` is rejected, so reasoning cannot be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, true, true, true, true, true).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 5, 18)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.subscription, Some(true));
        // GPT-6.3 Astra does not support pro reasoning mode.
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_2_astra_uses_latest_metadata() {
        let details = map_model(model("gpt-6.2-astra")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6.2 Astra"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` is rejected, so reasoning cannot be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, true, true, true, true, true).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 5, 18)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.subscription, Some(true));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_2_sol_uses_latest_metadata() {
        let details = map_model(model("gpt-6.2-sol")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6.2 Sol"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` is rejected, so reasoning cannot be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, true, true, true, true, true).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 6, 1)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.subscription, Some(true));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_astra_uses_latest_metadata() {
        let details = map_model(model("gpt-6-astra")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6 Astra"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` is rejected, so reasoning cannot be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, true, true, true, true, true).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 4, 30)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_1_sol_uses_latest_metadata() {
        let details = map_model(model("gpt-6.1-sol")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6.1 Sol"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` and `minimal` are rejected, so reasoning cannot be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, true, true, true, true, true).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 4, 30)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_1_terra_uses_latest_metadata() {
        let details = map_model(model("gpt-6.1-terra")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6.1 Terra"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // `none` is accepted, so reasoning can be turned off.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true
            ))
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 6, 1)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.subscription, Some(true));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_sol_uses_latest_metadata() {
        let details = map_model(model("gpt-6-sol")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6 Sol"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        // Unlike Astra, `none` is accepted, so reasoning stays disableable.
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true,
            ))
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 4, 20)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_6_luna_uses_latest_metadata() {
        let details = map_model(model("gpt-6-luna")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-6 Luna"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true,
            ))
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 5, 18)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_5_6_sol_uses_latest_metadata() {
        let details = map_model(model("gpt-5.6-sol")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Sol"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true,
            ))
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2026, 2, 16)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_5_6_alias_resolves_to_sol_metadata() {
        let details = map_model(model("gpt-5.6")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Sol"));
    }

    #[test]
    fn gpt_5_6_terra_uses_latest_metadata() {
        let details = map_model(model("gpt-5.6-terra")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Terra"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true,
            ))
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_5_6_luna_uses_latest_metadata() {
        let details = map_model(model("gpt-5.6-luna")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Luna"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, true,
            ))
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            REASONING_PRO_MODE,
            PERSISTED_REASONING,
            EXPLICIT_PROMPT_CACHING
        ]);
    }

    #[test]
    fn gpt_5_5_uses_latest_metadata() {
        let details = map_model(model("gpt-5.5")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.5"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(
                false, true, true, true, true, false,
            ))
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2025, 12, 1)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![TEMP_REQUIRES_NO_REASONING]);
    }

    #[test]
    fn gpt_5_5_pro_marks_streaming_as_unsupported() {
        let details = map_model(model("gpt-5.5-pro")).unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.5 pro"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.max_output_tokens, Some(128_000));
        assert_eq!(
            details.reasoning,
            Some(ReasoningDetails::leveled(false, false, true, true, true, false).always_on())
        );
        assert_eq!(
            details.knowledge_cutoff,
            chrono::NaiveDate::from_ymd_opt(2025, 12, 1)
        );
        assert_eq!(details.deprecated, Some(ModelDeprecation::Active));
        assert_eq!(details.features, vec![
            TEMP_REQUIRES_NO_REASONING,
            STREAMING_UNSUPPORTED
        ]);
    }

    /// The retirement notice names only the dated snapshot: the rolling `gpt-5`
    /// alias carries the migration note without a date, while the snapshot
    /// carries the announced shutdown date.
    #[test]
    fn gpt_5_alias_deprecated_without_retirement_date() {
        let alias = map_model(model("gpt-5")).unwrap();
        assert_eq!(
            alias.deprecated,
            Some(ModelDeprecation::deprecated(
                &"recommended replacement: gpt-5.5",
                None,
            ))
        );

        let snapshot = map_model(model("gpt-5-2025-08-07")).unwrap();
        assert_eq!(
            snapshot.deprecated,
            Some(ModelDeprecation::deprecated(
                &"recommended replacement: gpt-5.5",
                chrono::NaiveDate::from_ymd_opt(2026, 12, 11),
            ))
        );
    }
}

mod create_request {
    use std::time::Duration;

    use chrono::{DateTime, TimeZone as _, Utc};
    use jp_config::{
        AppConfig,
        assistant::request::CachePolicy,
        model::{
            id::{ModelIdConfig, ModelIdOrAliasConfig, ProviderId},
            parameters::{CustomReasoningConfig, ReasoningConfig, ReasoningEffort},
        },
        providers::llm::LlmProviderConfig,
    };
    use jp_conversation::{
        ConversationStream,
        event::{ChatRequest, ConversationEvent, TurnStart},
        thread::ThreadBuilder,
    };
    use serde_json::{Value, json};

    use super::super::{ModelResponse, map_model};
    use crate::{provider::tests::test_support::build_request_value, query::ChatQuery};

    /// Build the request body for a one-question conversation on `model`,
    /// created at `created_at`, with the default cache policy.
    fn request_for(model: &str, created_at: DateTime<Utc>) -> Value {
        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: model.parse().unwrap(),
        })
        .into();

        let mut stream = ConversationStream::new(config.into()).with_created_at(created_at);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), created_at),
            ConversationEvent::new(ChatRequest::from("A question"), created_at),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: model.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()
    }

    /// On models that bill cache writes, a `prompt_cache_key` only partitions
    /// the cache: two keys never share an entry, even for identical prefixes.
    /// Sending none lets a new conversation read the tools and system prompt
    /// that an earlier one already wrote.
    #[test]
    fn explicit_caching_model_sends_no_prompt_cache_key() {
        let created_at = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap();

        let request = request_for("gpt-6-sol", created_at);

        assert_eq!(request.get("prompt_cache_key"), None);
    }

    fn request_with_cache(model: &str, cache: CachePolicy) -> Value {
        let created_at = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: model.parse().unwrap(),
        })
        .into();
        config.assistant.request.cache = cache;

        let mut stream = ConversationStream::new(config.into()).with_created_at(created_at);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), created_at),
            ConversationEvent::new(ChatRequest::from("A question"), created_at),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: model.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()
    }

    #[test]
    fn long_cache_requests_a_12_hour_ttl() {
        let request = request_with_cache("gpt-6.2-sol", CachePolicy::Long);

        assert_eq!(request["prompt_cache_options"], json!({ "ttl": "12h" }));
    }

    /// 30 minutes is the API default, so the short policy sends nothing.
    #[test]
    fn short_cache_leaves_the_default_ttl() {
        let request = request_with_cache("gpt-6.2-sol", CachePolicy::Short);

        assert_eq!(request.get("prompt_cache_options"), None);
    }

    /// A custom duration rounds to the nearer of 30 minutes and 12 hours, which
    /// are the only TTLs the API accepts.
    /// The midpoint is 6h15m.
    #[test]
    fn custom_cache_duration_rounds_to_the_nearer_ttl() {
        let below =
            request_with_cache("gpt-6.2-sol", CachePolicy::Custom(Duration::from_mins(374)));
        let at = request_with_cache("gpt-6.2-sol", CachePolicy::Custom(Duration::from_mins(375)));

        assert_eq!(below.get("prompt_cache_options"), None);
        assert_eq!(at["prompt_cache_options"], json!({ "ttl": "12h" }));
    }

    #[test]
    fn off_cache_disables_caching_with_explicit_mode() {
        let request = request_with_cache("gpt-6.2-sol", CachePolicy::Off);

        assert_eq!(
            request["prompt_cache_options"],
            json!({ "mode": "explicit" })
        );
    }

    /// Models before GPT-5.6 reject `prompt_cache_options` outright.
    #[test]
    fn long_cache_sends_no_cache_options_to_implicit_caching_models() {
        let request = request_with_cache("gpt-5.5", CachePolicy::Long);

        assert_eq!(request.get("prompt_cache_options"), None);
    }

    /// Older models route requests to a cache by `prompt_cache_key`, and one
    /// key's machine overflows past roughly 15 requests per minute.
    /// Each conversation gets its own key, so concurrent conversations do not
    /// push each other's history off the machine that caches it.
    #[test]
    fn implicit_caching_model_keys_the_cache_per_conversation() {
        let first = request_for(
            "gpt-5.5",
            Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap(),
        );
        let second = request_for(
            "gpt-5.5",
            Utc.with_ymd_and_hms(2026, 9, 2, 0, 0, 0).unwrap(),
        );

        assert_eq!(
            first["prompt_cache_key"],
            json!("jp:conversation:1788220800000000")
        );
        assert_eq!(
            second["prompt_cache_key"],
            json!("jp:conversation:1788307200000000")
        );
    }

    /// GPT-6 Astra rejects `effort: none`, so `reasoning = "off"` falls back to
    /// its lowest supported level instead of the explicit disable other OpenAI
    /// models accept.
    /// Reasoning is then always active, which is what strips `temperature` and
    /// `top_p` — parameters the model rejects outright.
    #[test]
    fn astra_reasoning_off_sends_low_effort_and_strips_sampling() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-6-astra".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
        config.assistant.model.parameters.temperature = Some(0.7);
        config.assistant.model.parameters.top_p = Some(0.9);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: "gpt-6-astra".to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 9, 3, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            request.contains(r#""effort":"low""#),
            "reasoning not clamped to the lowest supported effort: {request}"
        );
        assert!(
            !request.contains(r#""temperature":"#),
            "temperature not stripped: {request}"
        );
        assert!(
            !request.contains(r#""top_p":"#),
            "top_p not stripped: {request}"
        );
    }

    /// GPT-6 Sol and Luna accept `effort: none`, so `reasoning = "off"`
    /// disables reasoning outright.
    /// With reasoning off, `temperature` and `top_p` are valid and must reach
    /// the request.
    #[test]
    fn sol_reasoning_off_sends_none_effort_and_keeps_sampling() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-6-sol".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
        config.assistant.model.parameters.temperature = Some(0.5);
        config.assistant.model.parameters.top_p = Some(0.25);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: "gpt-6-sol".to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 9, 22, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            request.contains(r#""effort":"none""#),
            "reasoning not explicitly disabled: {request}"
        );
        assert!(
            request.contains(r#""temperature":0.5"#),
            "temperature dropped: {request}"
        );
        assert!(
            request.contains(r#""top_p":0.25"#),
            "top_p dropped: {request}"
        );
    }

    /// The `reasoning` object sent to `model` for an explicit `effort`.
    fn reasoning_for_effort(model: &str, effort: ReasoningEffort) -> Value {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: model.parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning =
            Some(ReasoningConfig::Custom(CustomReasoningConfig {
                effort,
                exclude: false,
            }));

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: model.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 9, 30, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()["reasoning"]
            .clone()
    }

    /// GPT-6.1 Sol rejects `minimal` and `none`, so an explicit `xlow` or
    /// `none` effort is sent as `low`, its lowest level.
    #[test]
    fn sol_6_1_clamps_efforts_below_low_to_low() {
        assert_eq!(
            reasoning_for_effort("gpt-6.1-sol", ReasoningEffort::Xlow)["effort"],
            json!("low")
        );
        assert_eq!(
            reasoning_for_effort("gpt-6.1-sol", ReasoningEffort::None)["effort"],
            json!("low")
        );
    }

    /// GPT-6.3 Astra accepts only `low` through `max`.
    #[test]
    fn gpt_6_3_astra_clamps_efforts_below_low_to_low() {
        assert_eq!(
            reasoning_for_effort("gpt-6.3-astra", ReasoningEffort::Xlow)["effort"],
            json!("low")
        );
        assert_eq!(
            reasoning_for_effort("gpt-6.3-astra", ReasoningEffort::None)["effort"],
            json!("low")
        );
    }

    /// GPT-6.2 Astra and Sol reject `none`, and OpenAI's migration guide maps
    /// `minimal` to `low`, so both are sent as `low`.
    #[test]
    fn gpt_6_2_clamps_efforts_below_low_to_low() {
        assert_eq!(
            reasoning_for_effort("gpt-6.2-astra", ReasoningEffort::Xlow)["effort"],
            json!("low")
        );
        assert_eq!(
            reasoning_for_effort("gpt-6.2-astra", ReasoningEffort::None)["effort"],
            json!("low")
        );
        assert_eq!(
            reasoning_for_effort("gpt-6.2-sol", ReasoningEffort::Xlow)["effort"],
            json!("low")
        );
        assert_eq!(
            reasoning_for_effort("gpt-6.2-sol", ReasoningEffort::None)["effort"],
            json!("low")
        );
    }

    fn request_with_reasoning_off_and_sampling(model: &str) -> Value {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: model.parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
        config.assistant.model.parameters.temperature = Some(0.7);
        config.assistant.model.parameters.top_p = Some(0.9);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let details = map_model(ModelResponse {
            id: model.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 11, 17, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap();

        build_request_value(
            ProviderId::Openai,
            &providers,
            &details,
            ChatQuery::from(thread),
        )
        .unwrap()
    }

    /// GPT-6.2 rejects `effort: none`, `temperature`, and `top_p`, so
    /// `reasoning = "off"` sends its lowest effort and drops both sampling
    /// parameters.
    #[test]
    fn gpt_6_2_astra_reasoning_off_sends_low_effort_and_strips_sampling() {
        let request = request_with_reasoning_off_and_sampling("gpt-6.2-astra");

        assert_eq!(request["reasoning"]["effort"], json!("low"));
        assert_eq!(request.get("temperature"), None);
        assert_eq!(request.get("top_p"), None);
    }

    #[test]
    fn gpt_6_2_sol_reasoning_off_sends_low_effort_and_strips_sampling() {
        let request = request_with_reasoning_off_and_sampling("gpt-6.2-sol");

        assert_eq!(request["reasoning"]["effort"], json!("low"));
        assert_eq!(request.get("temperature"), None);
        assert_eq!(request.get("top_p"), None);
    }

    #[test]
    fn gpt_6_3_astra_reasoning_off_sends_low_effort_and_strips_sampling() {
        let request = request_with_reasoning_off_and_sampling("gpt-6.3-astra");

        assert_eq!(request["reasoning"]["effort"], json!("low"));
        assert_eq!(request.get("temperature"), None);
        assert_eq!(request.get("top_p"), None);
    }
}

mod unknown_model {
    use chrono::{TimeZone as _, Utc};
    use jp_config::{
        AppConfig,
        model::{
            id::{ModelIdConfig, ModelIdOrAliasConfig, ProviderId},
            parameters::ReasoningConfig,
        },
        providers::llm::LlmProviderConfig,
    };
    use jp_conversation::{
        ConversationStream,
        event::{ChatRequest, ChatResponse, ConversationEvent, TurnStart},
        thread::ThreadBuilder,
    };

    use super::{
        super::{ENCRYPTED_CONTENT_KEY, ITEM_ID_KEY},
        test_support::catalog_model_details,
    };
    use crate::{
        model::{ModelDetails, ReasoningDetails},
        provider::tests::test_support::build_request_value,
        query::ChatQuery,
    };

    /// A model absent from the catalog (e.g. released after this binary was
    /// built) replays stored reasoning events that carry OpenAI item ids as
    /// native reasoning items — not as `<think>` fallback text, which the
    /// model would mimic in its visible output.
    #[test]
    fn replays_reasoning_natively() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("First question"), ts),
            ConversationEvent::new(ChatResponse::reasoning("Earlier reasoning."), ts)
                .with_metadata_field(ITEM_ID_KEY, "rs_123")
                .with_metadata_field(ENCRYPTED_CONTENT_KEY, "encrypted-blob"),
            ConversationEvent::new(ChatResponse::message("First answer."), ts),
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("Second question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            !request.contains("<think>"),
            "reasoning replayed as fallback text: {request}"
        );
        assert!(
            request.contains(r#""type":"reasoning""#) && request.contains("encrypted-blob"),
            "native reasoning item missing from request: {request}"
        );
    }

    /// OpenAI item provenance wins over target-model capability metadata.
    /// A native reasoning item remains native even when continuing with a model
    /// cataloged as not supporting reasoning; the API owns compatibility.
    #[test]
    fn native_reasoning_replay_ignores_target_capability() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("First question"), ts),
            ConversationEvent::new(ChatResponse::reasoning("Earlier reasoning."), ts)
                .with_metadata_field(ITEM_ID_KEY, "rs_123")
                .with_metadata_field(ENCRYPTED_CONTENT_KEY, "encrypted-blob"),
            ConversationEvent::new(ChatResponse::message("First answer."), ts),
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("Second question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let mut model = ModelDetails::empty("openai/gpt-4o".parse().unwrap());
        model.reasoning = Some(ReasoningDetails::unsupported());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            request.contains(r#""type":"reasoning""#) && request.contains("encrypted-blob"),
            "native reasoning item missing from request: {request}"
        );
        assert!(!request.contains("<think>"));
    }

    /// Active reasoning on a model absent from the catalog strips `temperature`
    /// and `top_p`: unknown models are newer than this binary, and every
    /// GPT-5-era model rejects sampling parameters alongside active reasoning.
    #[test]
    fn active_reasoning_strips_temperature() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Auto);
        config.assistant.model.parameters.temperature = Some(0.7);
        config.assistant.model.parameters.top_p = Some(0.9);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            !request.contains(r#""temperature":"#),
            "temperature not stripped alongside active reasoning: {request}"
        );
        assert!(
            !request.contains(r#""top_p":"#),
            "top_p not stripped alongside active reasoning: {request}"
        );
    }

    /// `reasoning = "off"` on a model absent from the catalog sends `low`.
    /// Every OpenAI model since GPT-6 Astra rejects `none`, and omitting the
    /// field would let the model reason at its default effort.
    #[test]
    fn reasoning_off_sends_low_effort() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            request.contains(r#""effort":"low""#),
            "reasoning not sent at the lowest effort: {request}"
        );
    }

    /// Sampling parameters are dropped on a model absent from the catalog even
    /// with reasoning unconfigured: recent OpenAI models reason by default and
    /// reject `temperature` and `top_p` outright.
    #[test]
    fn unconfigured_reasoning_strips_sampling() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = None;
        config.assistant.model.parameters.temperature = Some(0.7);
        config.assistant.model.parameters.top_p = Some(0.9);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap();

        assert_eq!(request.get("temperature"), None);
        assert_eq!(request.get("top_p"), None);
    }

    /// A fine-tune of a non-reasoning model keeps its sampling parameters: its
    /// capabilities come from the base model, not from the unknown-model
    /// fallback.
    #[test]
    fn fine_tuned_non_reasoning_model_keeps_sampling() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
        let name = "ft:gpt-4.1-2025-04-14:acme::abc123";

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: name.parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = None;
        config.assistant.model.parameters.temperature = Some(0.2);
        config.assistant.model.parameters.top_p = Some(0.9);

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = catalog_model_details(name);
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap();

        assert_eq!(request["temperature"], serde_json::json!(0.2_f32));
        assert_eq!(request["top_p"], serde_json::json!(0.9_f32));
        assert_eq!(request.get("reasoning"), None);
    }

    /// Unconfigured reasoning on a model absent from the catalog omits the
    /// `reasoning` field entirely, keeping the model's default behavior.
    /// A non-reasoning deployment (e.g. a fine-tuned chat model) may reject the
    /// field, so it is only sent when the user explicitly configures reasoning.
    #[test]
    fn unconfigured_reasoning_omits_field() {
        let ts = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        let mut config = AppConfig::new_test();
        config.assistant.model.id = ModelIdOrAliasConfig::Id(ModelIdConfig {
            provider: ProviderId::Openai,
            name: "gpt-9".parse().unwrap(),
        })
        .into();
        config.assistant.model.parameters.reasoning = None;

        let mut stream = ConversationStream::new(config.into()).with_created_at(ts);
        stream.extend([
            ConversationEvent::new(TurnStart::default(), ts),
            ConversationEvent::new(ChatRequest::from("A question"), ts),
        ]);

        let thread = ThreadBuilder::new().with_events(stream).build().unwrap();

        // Dummy API key env var, mirroring the VCR harness.
        let env = if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned();
        let mut providers = LlmProviderConfig::default();
        providers.openai.api_key_env = env.into();

        let model = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let request = build_request_value(
            ProviderId::Openai,
            &providers,
            &model,
            ChatQuery::from(thread),
        )
        .unwrap()
        .to_string();

        assert!(
            !request.contains(r#""reasoning":"#),
            "reasoning field sent without explicit configuration: {request}"
        );
    }
}

mod convert_reasoning {
    use jp_config::model::parameters::{CustomReasoningConfig, ReasoningEffort};
    use openai_responses::types;

    use super::super::convert_reasoning;
    use crate::model::{ModelDetails, ReasoningDetails};

    fn model(reasoning: ReasoningDetails) -> ModelDetails {
        let mut details = ModelDetails::empty("openai/test-model".parse().unwrap());
        details.max_output_tokens = Some(128_000);
        details.reasoning = Some(reasoning);
        details
    }

    #[test]
    fn max_effort_is_sent_when_supported() {
        let details = model(ReasoningDetails::leveled(
            false, true, true, true, true, true,
        ));
        let config = convert_reasoning(
            CustomReasoningConfig {
                effort: ReasoningEffort::Max,
                exclude: false,
            },
            &details,
        );

        assert_eq!(config.effort, Some(types::ReasoningEffort::Max));
    }

    #[test]
    fn max_effort_degrades_to_xhigh_when_unsupported() {
        let details = model(ReasoningDetails::leveled(
            false, true, true, true, true, false,
        ));
        let config = convert_reasoning(
            CustomReasoningConfig {
                effort: ReasoningEffort::Max,
                exclude: false,
            },
            &details,
        );

        assert_eq!(config.effort, Some(types::ReasoningEffort::XHigh));
    }

    /// A model absent from the catalog has no effort ladder to clamp against,
    /// so `none` and `minimal`, which no OpenAI model since GPT-6 Astra
    /// accepts, are sent as `low`.
    #[test]
    fn unknown_model_sends_efforts_below_low_as_low() {
        let details = ModelDetails::empty("openai/gpt-9".parse().unwrap());
        let effort = |effort| {
            convert_reasoning(
                CustomReasoningConfig {
                    effort,
                    exclude: false,
                },
                &details,
            )
            .effort
        };

        assert_eq!(
            effort(ReasoningEffort::None),
            Some(types::ReasoningEffort::Low)
        );
        assert_eq!(
            effort(ReasoningEffort::Xlow),
            Some(types::ReasoningEffort::Low)
        );
        assert_eq!(
            effort(ReasoningEffort::Low),
            Some(types::ReasoningEffort::Low)
        );
    }
}

mod parse_reasoning_mode {
    use openai_responses::types;

    use super::super::{REASONING_PRO_MODE, parse_reasoning_mode};
    use crate::model::ModelDetails;

    fn model(features: Vec<&'static str>) -> ModelDetails {
        let mut details = ModelDetails::empty("openai/test-model".parse().unwrap());
        details.features = features;
        details
    }

    #[test]
    fn pro_is_sent_when_supported() {
        assert_eq!(
            parse_reasoning_mode("pro", &model(vec![REASONING_PRO_MODE])),
            Some(types::ReasoningMode::Pro)
        );
    }

    #[test]
    fn pro_is_skipped_when_unsupported() {
        assert_eq!(parse_reasoning_mode("pro", &model(vec![])), None);
    }

    #[test]
    fn standard_and_unknown_values_are_ignored() {
        let details = model(vec![REASONING_PRO_MODE]);

        assert_eq!(parse_reasoning_mode("standard", &details), None);
        assert_eq!(parse_reasoning_mode("turbo", &details), None);
    }
}

mod synthesize_non_streaming_output_item_events {
    use openai_responses::types;
    use serde_json::{Map, json};

    use super::super::{
        ENCRYPTED_CONTENT_KEY, ITEM_ID_KEY, PHASE_KEY, ReasoningState, StreamedArguments,
        map_event, synthesize_non_streaming_output_item_events,
    };
    use crate::{event::Event, provider::notices::SeenNotices};

    fn output_item(value: serde_json::Value) -> types::OutputItem {
        serde_json::from_value(value).unwrap()
    }

    fn collect_events(
        index: usize,
        item: types::OutputItem,
        is_structured: bool,
        reasoning_enabled: bool,
    ) -> Vec<Event> {
        let mut reasoning = ReasoningState::default();
        let mut arguments = StreamedArguments::default();
        synthesize_non_streaming_output_item_events(index, item)
            .into_iter()
            .flat_map(|event| {
                map_event(
                    event,
                    is_structured,
                    reasoning_enabled,
                    &mut reasoning,
                    &mut arguments,
                    &SeenNotices::default(),
                )
            })
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn message_item_emits_message_and_flush_metadata() {
        let events = collect_events(
            0,
            output_item(json!({
                "type": "message",
                "id": "msg_123",
                "status": "completed",
                "role": "assistant",
                "phase": "final_answer",
                "content": [{
                    "type": "output_text",
                    "annotations": [],
                    "logprobs": [],
                    "text": "hello"
                }]
            })),
            false,
            true,
        );

        assert_eq!(events, vec![
            Event::message(0, ""),
            Event::message(0, "hello"),
            Event::flush_with_metadata(
                0,
                Map::from_iter([
                    (PHASE_KEY.to_owned(), "final_answer".into()),
                    (ITEM_ID_KEY.to_owned(), "msg_123".into()),
                ])
            ),
        ]);
    }

    #[test]
    fn refusal_item_reuses_message_streaming_path() {
        let events = collect_events(
            0,
            output_item(json!({
                "type": "message",
                "id": "msg_456",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "refusal",
                    "refusal": "nope"
                }]
            })),
            false,
            true,
        );

        assert_eq!(events, vec![
            Event::message(0, ""),
            Event::message(0, "nope"),
            Event::flush_with_metadata(
                0,
                Map::from_iter([(ITEM_ID_KEY.to_owned(), "msg_456".into())])
            ),
        ]);
    }

    #[test]
    fn reasoning_item_emits_empty_reasoning_and_metadata() {
        let events = collect_events(
            1,
            output_item(json!({
                "type": "reasoning",
                "id": "rs_123",
                "status": "completed",
                "summary": [],
                "encrypted_content": "enc"
            })),
            false,
            true,
        );

        assert_eq!(events, vec![
            Event::reasoning(1, ""),
            Event::flush_with_metadata(
                1,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_123".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc".into()),
                ])
            ),
        ]);
    }

    #[test]
    fn multiple_reasoning_summaries_are_separated_by_a_paragraph_break() {
        let events = collect_events(
            1,
            output_item(json!({
                "type": "reasoning",
                "id": "rs_123",
                "status": "completed",
                "summary": [
                    {"type": "summary_text", "text": "**First**\n\nOne."},
                    {"type": "summary_text", "text": "**Second**\n\nTwo."}
                ],
                "encrypted_content": "enc"
            })),
            false,
            true,
        );

        assert_eq!(events, vec![
            Event::reasoning(1, ""),
            Event::reasoning(1, "**First**\n\nOne."),
            Event::reasoning(1, "\n\n"),
            Event::reasoning(1, "**Second**\n\nTwo."),
            Event::flush_with_metadata(
                1,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_123".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc".into()),
                ])
            ),
        ]);
    }

    #[test]
    fn reasoning_item_is_skipped_when_reasoning_is_disabled() {
        let events = collect_events(
            1,
            output_item(json!({
                "type": "reasoning",
                "id": "rs_123",
                "status": "completed",
                "summary": [],
                "encrypted_content": "enc"
            })),
            false,
            false,
        );

        assert_eq!(events, [] as [Event; 0]);
    }

    #[test]
    fn function_call_item_emits_tool_call_events() {
        let events = collect_events(
            2,
            output_item(json!({
                "type": "function_call",
                "id": "fc_123",
                "status": "completed",
                "arguments": "{\"foo\":\"bar\"}",
                "call_id": "call_123",
                "name": "run_me"
            })),
            false,
            true,
        );

        assert_eq!(events, vec![
            Event::tool_call_start(2, "call_123", "run_me"),
            Event::tool_call_args(2, "{\"foo\":\"bar\"}"),
            Event::flush(2),
        ]);
    }
}

mod map_event {
    use jp_conversation::event::{ChatResponse, ToolCallRequest};
    use openai_responses::types;
    use serde_json::{Map, json};

    use super::super::{
        ENCRYPTED_CONTENT_KEY, ITEM_ID_KEY, ReasoningState, StreamedArguments, map_event,
    };
    use crate::{event::Event, event_builder::EventBuilder, provider::notices::SeenNotices};

    fn collect(event: types::Event) -> Vec<Event> {
        collect_sequence([event])
    }

    fn collect_sequence(events: impl IntoIterator<Item = types::Event>) -> Vec<Event> {
        let mut reasoning = ReasoningState::default();
        let mut arguments = StreamedArguments::default();
        let seen = SeenNotices::default();
        events
            .into_iter()
            .flat_map(|event| map_event(event, false, true, &mut reasoning, &mut arguments, &seen))
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn reasoning_delta(index: u64, text: &str) -> types::Event {
        types::Event::ReasoningSummaryTextDelta {
            output_index: index,
            item_id: format!("rs_{index}"),
            summary_index: 0,
            delta: text.to_owned(),
        }
    }

    #[test]
    fn function_call_added_emits_tool_call_start() {
        let events = collect(types::Event::OutputItemAdded {
            output_index: 2,
            item: serde_json::from_value(json!({
                "type": "function_call",
                "id": "fc_123",
                "status": "in_progress",
                "arguments": "",
                "call_id": "call_123",
                "name": "run_me"
            }))
            .unwrap(),
        });

        assert_eq!(events, vec![Event::tool_call_start(
            2, "call_123", "run_me"
        )]);
    }

    #[test]
    fn function_call_argument_delta_streams_as_tool_call_args() {
        let events = collect(types::Event::FunctionCallArgumentsDelta {
            delta: r#"{"path":"docs/rfd/drafts/D47"#.to_owned(),
            item_id: "fc_123".to_owned(),
            output_index: 2,
        });

        assert_eq!(events, vec![Event::tool_call_args(
            2,
            r#"{"path":"docs/rfd/drafts/D47"#
        )]);
    }

    /// A new summary part opens a distinct reasoning block, but its text
    /// arrives on the same stream as the previous part's.
    /// The break is what keeps the next part's leading `**Header**` from
    /// reading as inline bold continuing the previous sentence.
    #[test]
    fn reasoning_summary_part_boundary_emits_paragraph_break() {
        let events = collect(types::Event::ReasoningSummaryPartAdded {
            item_id: "rs_123".to_owned(),
            output_index: 0,
            summary_index: 1,
            part: serde_json::from_value(json!({"type": "summary_text", "text": ""})).unwrap(),
        });

        assert_eq!(events, vec![Event::reasoning(0, "\n\n")]);
    }

    #[test]
    fn consecutive_reasoning_items_preserve_separators_in_stored_content() {
        let wire_events: Vec<types::Event> = serde_json::from_value(json!([
            {"type": "response.output_item.added", "output_index": 0,
             "item": {"type": "reasoning", "id": "rs_123", "summary": []}},
            {"type": "response.reasoning_summary_part.added", "output_index": 0,
             "item_id": "rs_123", "summary_index": 0,
             "part": {"type": "summary_text", "text": ""}},
            {"type": "response.reasoning_summary_text.delta", "output_index": 0,
             "item_id": "rs_123", "summary_index": 0, "delta": "**First"},
            {"type": "response.reasoning_summary_text.delta", "output_index": 0,
             "item_id": "rs_123", "summary_index": 0, "delta": " section**"},
            {"type": "response.reasoning_summary_part.added", "output_index": 0,
             "item_id": "rs_123", "summary_index": 1,
             "part": {"type": "summary_text", "text": ""}},
            {"type": "response.reasoning_summary_text.delta", "output_index": 0,
             "item_id": "rs_123", "summary_index": 1, "delta": "**Second section**"},
            {"type": "response.reasoning_summary_text.done", "output_index": 0,
             "item_id": "rs_123", "summary_index": 1, "text": "**Second section**"},
            {"type": "response.reasoning_summary_part.done", "output_index": 0,
             "item_id": "rs_123", "summary_index": 1,
             "part": {"type": "summary_text", "text": "**Second section**"}},
            {"type": "response.output_item.done", "output_index": 0,
             "item": {"type": "reasoning", "id": "rs_123", "encrypted_content": "enc1",
                      "summary": [{"type": "summary_text", "text": "**First section**"},
                                  {"type": "summary_text", "text": "**Second section**"}]}},
            {"type": "response.output_item.added", "output_index": 1,
             "item": {"type": "reasoning", "id": "rs_456", "summary": []}},
            {"type": "response.reasoning_summary_part.added", "output_index": 1,
             "item_id": "rs_456", "summary_index": 0,
             "part": {"type": "summary_text", "text": ""}},
            {"type": "response.reasoning_summary_text.delta", "output_index": 1,
             "item_id": "rs_456", "summary_index": 0, "delta": "**Third section**"},
            {"type": "response.output_item.done", "output_index": 1,
             "item": {"type": "reasoning", "id": "rs_456", "encrypted_content": "enc2",
                      "summary": [{"type": "summary_text", "text": "**Third section**"}]}}
        ]))
        .unwrap();
        let events = collect_sequence(wire_events);

        assert_eq!(events, vec![
            Event::reasoning(0, ""),
            Event::reasoning(0, "**First"),
            Event::reasoning(0, " section**"),
            Event::reasoning(0, "\n\n"),
            Event::reasoning(0, "**Second section**"),
            Event::flush_with_metadata(
                0,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_123".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc1".into()),
                ])
            ),
            Event::reasoning(1, ""),
            Event::reasoning(1, "\n\n**Third section**"),
            Event::flush_with_metadata(
                1,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_456".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc2".into()),
                ])
            ),
        ]);

        let mut builder = EventBuilder::new();
        let mut stored = vec![];
        for event in events {
            match event {
                Event::Part {
                    index,
                    part,
                    metadata,
                } => builder.handle_part(index, part, metadata),
                Event::Flush { index, metadata } => {
                    stored.push(
                        builder
                            .handle_flush(index, metadata)
                            .unwrap()
                            .unwrap()
                            .into_chat_response()
                            .unwrap(),
                    );
                }
                event => panic!("Unexpected event: {event:?}"),
            }
        }
        assert_eq!(stored, vec![
            ChatResponse::reasoning("**First section**\n\n**Second section**"),
            ChatResponse::reasoning("\n\n**Third section**"),
        ]);
    }

    #[test]
    fn cross_item_separator_accounts_for_existing_newlines() {
        for (first, next, expected) in [
            ("First", "Next", "\n\nNext"),
            ("First\n", "Next", "\nNext"),
            ("First\n\n", "Next", "Next"),
            ("First", "\nNext", "\n\nNext"),
            ("First\n", "\nNext", "\nNext"),
            ("First", "\n\nNext", "\n\nNext"),
            ("First\r\n\r\n", "Next", "Next"),
            ("First\n \n", "Next", "Next"),
        ] {
            let events = collect_sequence([reasoning_delta(0, first), reasoning_delta(1, next)]);
            assert_eq!(events, vec![
                Event::reasoning(0, first),
                Event::reasoning(1, expected)
            ]);
        }
    }

    #[test]
    fn cross_item_separator_survives_empty_items_and_split_whitespace() {
        let events = collect_sequence([
            reasoning_delta(0, "First"),
            reasoning_delta(1, ""),
            reasoning_delta(2, "\n"),
            reasoning_delta(2, ""),
            reasoning_delta(2, "Next"),
            reasoning_delta(2, " chunk"),
            reasoning_delta(3, "\n"),
            reasoning_delta(3, "\n"),
            reasoning_delta(3, "Last"),
        ]);
        assert_eq!(events, vec![
            Event::reasoning(0, "First"),
            Event::reasoning(1, ""),
            Event::reasoning(2, "\n"),
            Event::reasoning(2, ""),
            Event::reasoning(2, "\nNext"),
            Event::reasoning(2, " chunk"),
            Event::reasoning(3, "\n"),
            Event::reasoning(3, "\n"),
            Event::reasoning(3, "Last"),
        ]);
    }

    #[test]
    fn message_and_tool_boundaries_discard_pending_reasoning_separation() {
        for (item, expected) in [
            (
                json!({
                    "type": "message", "id": "msg_123", "status": "in_progress",
                    "role": "assistant", "content": []
                }),
                Event::message(1, ""),
            ),
            (
                json!({
                    "type": "function_call", "id": "fc_123", "call_id": "call_123",
                    "name": "run_me", "arguments": "", "status": "in_progress"
                }),
                Event::tool_call_start(1, "call_123", "run_me"),
            ),
        ] {
            let events = collect_sequence([
                reasoning_delta(0, "First"),
                types::Event::OutputItemAdded {
                    output_index: 1,
                    item: serde_json::from_value(item).unwrap(),
                },
                reasoning_delta(2, "Next"),
            ]);
            assert_eq!(events, vec![
                Event::reasoning(0, "First"),
                expected,
                Event::reasoning(2, "Next")
            ]);
        }
    }

    #[test]
    fn reasoning_item_done_emits_only_flush() {
        for text in ["**Heading**", "**Heading**\n", "**Heading**\n\n", "", " \n"] {
            let events = collect(types::Event::OutputItemDone {
                output_index: 0,
                item: serde_json::from_value(json!({
                    "type": "reasoning", "id": "rs_123", "encrypted_content": "enc",
                    "summary": [{"type": "summary_text", "text": text}]
                }))
                .unwrap(),
            });
            let expected = vec![Event::flush_with_metadata(
                0,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_123".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc".into()),
                ]),
            )];
            assert_eq!(events, expected, "summary text: {text:?}");
        }
    }

    #[test]
    fn reasoning_item_done_is_skipped_when_reasoning_is_disabled() {
        let events = map_event(
            types::Event::OutputItemDone {
                output_index: 0,
                item: serde_json::from_value(json!({
                    "type": "reasoning", "id": "rs_123", "encrypted_content": "enc",
                    "summary": [{"type": "summary_text", "text": "**Heading**"}]
                }))
                .unwrap(),
            },
            false,
            false,
            &mut ReasoningState::default(),
            &mut StreamedArguments::default(),
            &SeenNotices::default(),
        );
        assert!(events.is_empty());
    }

    #[test]
    fn first_reasoning_summary_part_emits_no_break() {
        let events = collect(types::Event::ReasoningSummaryPartAdded {
            item_id: "rs_123".to_owned(),
            output_index: 0,
            summary_index: 0,
            part: serde_json::from_value(json!({"type": "summary_text", "text": ""})).unwrap(),
        });

        assert_eq!(events, [] as [Event; 0]);
    }

    #[test]
    fn reasoning_summary_part_boundary_is_skipped_when_reasoning_is_disabled() {
        let events = map_event(
            types::Event::ReasoningSummaryPartAdded {
                item_id: "rs_123".to_owned(),
                output_index: 0,
                summary_index: 1,
                part: serde_json::from_value(json!({"type": "summary_text", "text": ""})).unwrap(),
            },
            false,
            false,
            &mut ReasoningState::default(),
            &mut StreamedArguments::default(),
            &SeenNotices::default(),
        );

        assert!(events.is_empty());
    }

    fn function_call_delta(index: u64, delta: &str) -> types::Event {
        types::Event::FunctionCallArgumentsDelta {
            delta: delta.to_owned(),
            item_id: format!("fc_{index}"),
            output_index: index,
        }
    }

    fn function_call_done(index: u64, arguments: &str) -> types::Event {
        types::Event::OutputItemDone {
            output_index: index,
            item: serde_json::from_value(json!({
                "type": "function_call",
                "id": format!("fc_{index}"),
                "status": "completed",
                "arguments": arguments,
                "call_id": format!("call_{index}"),
                "name": "run_me"
            }))
            .unwrap(),
        }
    }

    #[test]
    fn function_call_done_after_complete_deltas_emits_only_flush() {
        let events = collect_sequence([
            function_call_delta(2, r#"{"path":"#),
            function_call_delta(2, r#""x"}"#),
            function_call_done(2, r#"{"path":"x"}"#),
        ]);

        assert_eq!(events, vec![
            Event::tool_call_args(2, r#"{"path":"#),
            Event::tool_call_args(2, r#""x"}"#),
            Event::flush(2),
        ]);
    }

    // The subscription host sends parallel calls without any deltas; the
    // finished item is the only place their arguments arrive.
    #[test]
    fn function_call_done_emits_the_arguments_no_delta_delivered() {
        let events = collect(function_call_done(2, r#"{"path":"x"}"#));

        assert_eq!(events, vec![
            Event::tool_call_args(2, r#"{"path":"x"}"#),
            Event::flush(2),
        ]);
    }

    #[test]
    fn function_call_done_emits_the_arguments_the_deltas_stopped_short_of() {
        let events = collect_sequence([
            function_call_delta(2, r#"{"path":"#),
            function_call_done(2, r#"{"path":"x"}"#),
        ]);

        assert_eq!(events, vec![
            Event::tool_call_args(2, r#"{"path":"#),
            Event::tool_call_args(2, r#""x"}"#),
            Event::flush(2),
        ]);
    }

    #[test]
    fn function_call_done_contradicting_its_deltas_fails_the_stream() {
        let mut reasoning = ReasoningState::default();
        let mut arguments = StreamedArguments::default();
        let mut events = vec![];
        for event in [
            function_call_delta(2, r#"{"path": "y"}"#),
            function_call_done(2, r#"{"path":"x"}"#),
        ] {
            events.extend(map_event(
                event,
                false,
                true,
                &mut reasoning,
                &mut arguments,
                &SeenNotices::default(),
            ));
        }

        let error = events.pop().unwrap().unwrap_err();
        assert_eq!(
            error.message(),
            "OpenAI's finished `run_me` call contradicts its streamed arguments."
        );
        assert_eq!(
            events.into_iter().collect::<Result<Vec<_>, _>>().unwrap(),
            vec![Event::tool_call_args(2, r#"{"path": "y"}"#)]
        );
    }

    #[test]
    fn function_call_arguments_are_tracked_per_output_index() {
        let events = collect_sequence([
            function_call_delta(1, r#"{"path":"a"}"#),
            function_call_done(2, r#"{"path":"b"}"#),
            function_call_done(1, r#"{"path":"a"}"#),
        ]);

        assert_eq!(events, vec![
            Event::tool_call_args(1, r#"{"path":"a"}"#),
            Event::tool_call_args(2, r#"{"path":"b"}"#),
            Event::flush(2),
            Event::flush(1),
        ]);
    }

    fn ticket_show_added(index: u64) -> serde_json::Value {
        json!({
            "type": "response.output_item.added", "output_index": index,
            "item": {"type": "function_call", "id": format!("fc_{index}"),
                     "status": "in_progress", "arguments": "",
                     "call_id": format!("call_{index}"), "name": "ticket_show"}
        })
    }

    fn ticket_show_done(index: u64, arguments: &str) -> serde_json::Value {
        json!({
            "type": "response.output_item.done", "output_index": index,
            "item": {"type": "function_call", "id": format!("fc_{index}"),
                     "status": "completed", "arguments": arguments,
                     "call_id": format!("call_{index}"), "name": "ticket_show"}
        })
    }

    fn ticket_show_request(index: u64, ticket: &str) -> ToolCallRequest {
        ToolCallRequest {
            id: format!("call_{index}"),
            name: "ticket_show".to_owned(),
            arguments: Map::from_iter([("ops".to_owned(), json!([{"id": ticket}]))]),
        }
    }

    /// Run wire events through [`map_event`] and [`EventBuilder`] and return
    /// the resulting [`ToolCallRequest`]s.
    fn stored_tool_calls(wire_events: serde_json::Value) -> Vec<ToolCallRequest> {
        let wire_events: Vec<types::Event> = serde_json::from_value(wire_events).unwrap();
        let mut builder = EventBuilder::new();
        let mut stored = vec![];
        for event in collect_sequence(wire_events) {
            match event {
                Event::Part {
                    index,
                    part,
                    metadata,
                } => builder.handle_part(index, part, metadata),
                Event::Flush { index, metadata } => {
                    stored.push(
                        builder
                            .handle_flush(index, metadata)
                            .unwrap()
                            .unwrap()
                            .into_tool_call_request()
                            .unwrap(),
                    );
                }
                event => panic!("Unexpected event: {event:?}"),
            }
        }
        stored
    }

    #[test]
    fn parallel_function_calls_without_deltas_keep_their_arguments() {
        let stored = stored_tool_calls(json!([
            ticket_show_added(0),
            ticket_show_added(1),
            ticket_show_done(0, r#"{"ops":[{"id":"T-1e92tft"}]}"#),
            ticket_show_done(1, r#"{"ops":[{"id":"T-1e932pe"}]}"#),
        ]));

        assert_eq!(stored, vec![
            ticket_show_request(0, "T-1e92tft"),
            ticket_show_request(1, "T-1e932pe"),
        ]);
    }
}

mod map_non_streaming_response {
    use openai_responses::types::{self, response::Response};
    use serde_json::{Map, json};

    use super::super::{
        ENCRYPTED_CONTENT_KEY, ITEM_ID_KEY, ReasoningState, StreamedArguments, map_event,
        map_non_streaming_response,
    };
    use crate::{
        event::{Event, FinishReason},
        provider::notices::SeenNotices,
    };

    fn response() -> Response {
        serde_json::from_value(json!({
            "id": "resp_123", "created_at": 1_577_836_800, "status": "completed",
            "model": "gpt-6-astra", "metadata": {}, "parallel_tool_calls": true,
            "reasoning": {}, "temperature": 1.0, "text": {"format": {"type": "text"}},
            "tool_choice": "auto", "tools": [], "top_p": 1.0, "truncation": "disabled", "store": false,
            "output": [
                {"type": "reasoning", "id": "rs_0", "encrypted_content": "enc0",
                 "summary": [{"type": "summary_text", "text": "First"}]},
                {"type": "reasoning", "id": "rs_1", "encrypted_content": "enc1", "summary": []},
                {"type": "reasoning", "id": "rs_2", "encrypted_content": "enc2",
                 "summary": [{"type": "summary_text", "text": "Next"}]}
            ]
        })).unwrap()
    }

    #[test]
    fn consecutive_items_share_state_across_non_streaming_output() {
        let events =
            map_non_streaming_response(response(), false, true, &SeenNotices::default()).unwrap();
        assert_eq!(events, vec![
            Event::reasoning(0, ""),
            Event::reasoning(0, "First"),
            Event::flush_with_metadata(
                0,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_0".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc0".into()),
                ])
            ),
            Event::reasoning(1, ""),
            Event::flush_with_metadata(
                1,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_1".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc1".into()),
                ])
            ),
            Event::reasoning(2, ""),
            Event::reasoning(2, "\n\nNext"),
            Event::flush_with_metadata(
                2,
                Map::from_iter([
                    (ITEM_ID_KEY.to_owned(), "rs_2".into()),
                    (ENCRYPTED_CONTENT_KEY.to_owned(), "enc2".into()),
                ])
            ),
            Event::Finished(FinishReason::Completed),
        ]);
    }

    #[test]
    fn terminal_event_discards_pending_reasoning_separation() {
        let mut reasoning = ReasoningState::default();
        assert_eq!(
            reasoning.delta(0, "First".into()),
            Event::reasoning(0, "First")
        );
        let events = map_event(
            types::Event::ResponseCompleted {
                response: response(),
            },
            false,
            true,
            &mut reasoning,
            &mut StreamedArguments::default(),
            &SeenNotices::default(),
        );
        assert_eq!(
            events.into_iter().collect::<Result<Vec<_>, _>>().unwrap(),
            vec![Event::Finished(FinishReason::Completed)]
        );
        assert_eq!(
            reasoning.delta(1, "Next".into()),
            Event::reasoning(1, "Next")
        );
    }

    fn response_with_transformations(transformations: &serde_json::Value) -> Response {
        serde_json::from_value(json!({
            "id": "resp_123", "created_at": 1_577_836_800, "status": "completed",
            "model": "gpt-6.2-sol", "metadata": {}, "parallel_tool_calls": true,
            "reasoning": {}, "temperature": 1.0, "text": {"format": {"type": "text"}},
            "tool_choice": "auto", "tools": [], "top_p": 1.0, "truncation": "disabled", "store": false,
            "output": [],
            "input_transformations": transformations,
        }))
        .unwrap()
    }

    fn removed(id: &str, reason: &str) -> serde_json::Value {
        json!({ "id": id, "action": "removed", "reason": reason, "type": "reasoning" })
    }

    /// Removals caused by an edited prefix or a model switch reach the user,
    /// one notice per reason, ahead of the finish event.
    #[test]
    fn removed_reasoning_is_reported_once_per_reason() {
        let response = response_with_transformations(&json!([
            removed("rs_1", "prefix_mismatch"),
            removed("rs_2", "prefix_mismatch"),
            removed("rs_3", "model_mismatch"),
        ]));

        let events =
            map_non_streaming_response(response, false, true, &SeenNotices::default()).unwrap();

        assert_eq!(events, vec![
            Event::Notice(
                "OpenAI dropped 2 reasoning items from earlier turns because the conversation \
                 before them changed (prefix_mismatch); the model may redo that reasoning."
                    .to_owned()
            ),
            Event::Notice(
                "OpenAI dropped 1 reasoning item from earlier turns because the conversation \
                 moved to a different or less capable model (model_mismatch); the model may redo \
                 that reasoning."
                    .to_owned()
            ),
            Event::Finished(FinishReason::Completed),
        ]);
    }

    /// `turn_boundary`, `end_user_mismatch`, and `organization_mismatch` do not
    /// result from mid-conversation edits, so they are only logged.
    #[test]
    fn other_removal_reasons_produce_no_notice() {
        let response = response_with_transformations(&json!([
            removed("rs_1", "turn_boundary"),
            removed("rs_2", "end_user_mismatch"),
            removed("rs_3", "organization_mismatch"),
        ]));

        let events =
            map_non_streaming_response(response, false, true, &SeenNotices::default()).unwrap();

        assert_eq!(events, vec![Event::Finished(FinishReason::Completed)]);
    }

    #[test]
    fn a_response_without_transformations_reports_nothing() {
        let events =
            map_non_streaming_response(response(), false, true, &SeenNotices::default()).unwrap();

        assert!(!events.iter().any(|event| matches!(event, Event::Notice(_))));
    }

    #[test]
    fn a_null_transformations_field_reports_nothing() {
        let response = response_with_transformations(&serde_json::Value::Null);

        let events =
            map_non_streaming_response(response, false, true, &SeenNotices::default()).unwrap();

        assert_eq!(events, vec![Event::Finished(FinishReason::Completed)]);
    }

    /// The streaming path reports removals from the terminal event, which
    /// carries the same final `Response`.
    #[test]
    fn streamed_terminal_event_reports_removed_reasoning() {
        let events = map_event(
            types::Event::ResponseCompleted {
                response: response_with_transformations(&json!([removed(
                    "rs_1",
                    "prefix_mismatch"
                )])),
            },
            false,
            true,
            &mut ReasoningState::default(),
            &mut StreamedArguments::default(),
            &SeenNotices::default(),
        );

        assert_eq!(
            events.into_iter().collect::<Result<Vec<_>, _>>().unwrap(),
            vec![
                Event::Notice(
                    "OpenAI dropped 1 reasoning item from earlier turns because the conversation \
                     before them changed (prefix_mismatch); the model may redo that reasoning."
                        .to_owned()
                ),
                Event::Finished(FinishReason::Completed),
            ]
        );
    }
}

mod map_non_streaming_finish_reason {
    use openai_responses::types;

    use super::super::map_non_streaming_finish_reason;
    use crate::event::{Event, FinishReason};

    #[test]
    fn completed_status_maps_to_completed() {
        let event =
            map_non_streaming_finish_reason(types::ResponseStatus::Completed, None).unwrap();

        assert_eq!(event, Event::Finished(FinishReason::Completed));
    }

    #[test]
    fn incomplete_max_output_tokens_maps_to_max_tokens() {
        let event = map_non_streaming_finish_reason(
            types::ResponseStatus::Incomplete,
            Some("max_output_tokens".to_owned()),
        )
        .unwrap();

        assert_eq!(event, Event::Finished(FinishReason::MaxTokens));
    }
}

/// Tests recorded against the real OpenAI API.
///
/// Record with a valid `OPENAI_API_KEY`:
///
/// ```sh
/// RECORD=1 just test -p jp_llm -j1 --no-fail-fast provider::openai::tests::recorded::
/// ```
///
/// Until the cassettes exist, these tests fail on replay.
mod recorded {
    use std::sync::Arc;

    use chrono::{TimeZone as _, Utc};
    use jp_attachment::Attachment;
    use jp_config::{assistant::request::CachePolicy, util::build};
    use jp_conversation::{ConversationStream, event::ChatResponse};
    use jp_test::{Result, function_name};
    use test_log::test;

    use super::super::{ModelResponse, PROVIDER, map_model};
    use crate::{
        model::ModelDetails,
        tests::test_support::{TestRequest, run_test},
    };

    /// Catalog `ModelDetails` for a real OpenAI model name, via `map_model` so
    /// the test cannot drift from the catalog entry.
    fn catalog_details(name: &str) -> ModelDetails {
        map_model(ModelResponse {
            id: name.to_owned(),
            _object: "model".to_owned(),
            _created: Utc.with_ymd_and_hms(2026, 4, 23, 0, 0, 0).unwrap(),
            _owned_by: "openai".to_owned(),
        })
        .unwrap()
    }

    /// Target the request at a real cataloged model: sets the config model id
    /// and replaces the test-default `ModelDetails` with the catalog entry.
    fn on_model(request: TestRequest, name: &str) -> TestRequest {
        let mut request = request.model(format!("openai/{name}").parse().unwrap());
        if let Some(details) = request.as_model_details_mut() {
            *details = catalog_details(name);
        }
        request
    }

    /// Set a catch-all parameter (`assistant.model.parameters.<key>`) on the
    /// request's base config.
    fn with_parameter(mut request: TestRequest, key: &str, value: &str) -> TestRequest {
        let Some(thread) = request.as_thread_mut() else {
            return request;
        };

        // Routed through the partial and re-resolved rather than mutated in
        // place: settings that inherit from `assistant` are filled during
        // resolution, so an in-place edit would leave them on the old value.
        let mut partial = thread.events.base_config().to_partial();
        partial
            .assistant
            .model
            .parameters
            .other
            .get_or_insert_default()
            .insert(key.to_owned(), serde_json::Value::from(value).into());
        let base = build(partial).expect("a valid test config");

        let placeholder = ConversationStream::new(thread.events.base_config());
        let stream = std::mem::replace(&mut thread.events, placeholder);
        thread.events = stream.with_base_config(Arc::new(base));

        request
    }

    /// Give the request a stable system prompt and text attachment, so the
    /// recorded body carries both explicit prompt-cache breakpoints: one at the
    /// end of the system prompt, one at the end of the attachments.
    fn with_cacheable_prefix(mut request: TestRequest) -> TestRequest {
        if let Some(thread) = request.as_thread_mut() {
            thread.system_prompt = Some("You are a concise assistant.".to_owned());
        }

        request.attachment(Attachment::text(
            "file:///notes.txt",
            "The magic number is 42.",
        ))
    }

    /// Disable prompt caching (`assistant.request.cache = off`) on the
    /// request's base config.
    fn with_cache_off(mut request: TestRequest) -> TestRequest {
        let Some(thread) = request.as_thread_mut() else {
            return request;
        };

        // Routed through the partial and re-resolved rather than mutated in
        // place: settings that inherit from `assistant` are filled during
        // resolution, so an in-place edit would leave them on the old value.
        let mut partial = thread.events.base_config().to_partial();
        partial.assistant.request.cache = Some(CachePolicy::Off);
        let base = build(partial).expect("a valid test config");

        let placeholder = ConversationStream::new(thread.events.base_config());
        let stream = std::mem::replace(&mut thread.events, placeholder);
        thread.events = stream.with_base_config(Arc::new(base));

        request
    }

    /// GPT-5.6 wire features against the real API: `reasoning.mode: "pro"`,
    /// `reasoning.context: "all_turns"`, and explicit prompt-cache breakpoints
    /// (after the system prompt and after the attachments).
    /// The second turn replays the first turn's reasoning items natively.
    ///
    /// The cassette pins the exact request bodies; the history assertion proves
    /// the model returned a native reasoning item (`openai_item_id`) that
    /// survives the round-trip.
    #[test(tokio::test)]
    async fn test_gpt_5_6_pro_reasoning_and_explicit_caching() -> Result {
        let first = with_parameter(
            with_cacheable_prefix(on_model(
                TestRequest::chat(PROVIDER)
                    .enable_reasoning()
                    .chat_request("What is 7 * 191? Reason it through step by step."),
                "gpt-5.6",
            )),
            "reasoning_mode",
            "pro",
        );

        let second = with_parameter(
            with_cacheable_prefix(on_model(
                TestRequest::chat(PROVIDER)
                    .enable_reasoning()
                    .chat_request("Repeat your previous answer."),
                "gpt-5.6",
            )),
            "reasoning_mode",
            "pro",
        )
        .assert_history(|history| {
            assert!(
                history.iter().any(|e| {
                    e.event
                        .as_chat_response()
                        .is_some_and(|r| matches!(r, ChatResponse::Reasoning { .. }))
                        && e.event.metadata.contains_key("openai_item_id")
                }),
                "expected a native reasoning item (openai_item_id) in history"
            );
        });

        run_test(PROVIDER, function_name!(), vec![first, second]).await
    }

    /// Prompt caching with a stable prefix above the 1024-token cacheable
    /// minimum: turn 1 writes the breakpoint-marked prefix to cache, turn 2
    /// sends the identical prefix and reads it back.
    ///
    /// JP discards `response.usage`, so cache activity cannot be asserted in
    /// code; the cassette captures the API's usage numbers instead.
    /// When (re-)recording, verify `cache_write_tokens > 0` in turn 1's
    /// `response.completed` event and `cached_tokens > 0` in turn 2's.
    #[test(tokio::test)]
    async fn test_gpt_5_6_prompt_cache_read_after_write() -> Result {
        // ~4000 tokens of stable attachment content, well above the minimum.
        let prefix = |mut request: TestRequest| {
            if let Some(thread) = request.as_thread_mut() {
                thread.system_prompt = Some("You are a concise assistant.".to_owned());
            }

            request.attachment(Attachment::text(
                "file:///novel.txt",
                "The quick brown fox jumps over the lazy dog. ".repeat(400),
            ))
        };

        let first = prefix(on_model(
            TestRequest::chat(PROVIDER).chat_request("What animal jumps over the dog?"),
            "gpt-5.6",
        ));

        let second = prefix(on_model(
            TestRequest::chat(PROVIDER).chat_request("And what animal gets jumped over?"),
            "gpt-5.6",
        ));

        run_test(PROVIDER, function_name!(), vec![first, second]).await
    }

    /// `assistant.request.cache = off` on a model that bills cache writes: the
    /// request carries `prompt_cache_options.mode = "explicit"` with no
    /// breakpoint markers and no `prompt_cache_key` — the only cache opt-out
    /// for these models.
    ///
    /// The request includes a system prompt and a text attachment, so the
    /// cassette pins that the markers are absent even when cacheable content is
    /// present.
    #[test(tokio::test)]
    async fn test_gpt_5_6_cache_off_sends_explicit_optout() -> Result {
        let request = with_cache_off(with_cacheable_prefix(on_model(
            TestRequest::chat(PROVIDER)
                .enable_reasoning()
                .chat_request("What is 7 * 191?"),
            "gpt-5.6",
        )));

        run_test(PROVIDER, function_name!(), vec![request]).await
    }

    /// Whether the Responses API accepts native reasoning items when the target
    /// model is cataloged as reasoning-unsupported (a conversation switched
    /// from a reasoning model to gpt-4o mid-conversation).
    ///
    /// Replay is provenance-driven: a stored `openai_item_id` always replays as
    /// a native reasoning item, regardless of the target model's catalog entry.
    /// If recording fails with a 400 on the second request, the API rejects
    /// that shape and replay needs a known-unsupported fallback.
    #[test(tokio::test)]
    async fn test_reasoning_history_replayed_to_reasoning_unsupported_model() -> Result {
        // Turn 1 on the default reasoning test model produces native
        // reasoning items (openai_item_id + encrypted content) in history.
        let first = TestRequest::chat(PROVIDER)
            .enable_reasoning()
            .chat_request("What is 7 * 191?");

        // Turn 2 targets gpt-4o, whose catalog entry says
        // `ReasoningDetails::Unsupported`. The stored reasoning items are
        // still sent natively.
        let second = on_model(
            TestRequest::chat(PROVIDER).chat_request("Repeat your previous answer."),
            "gpt-4o",
        )
        .assert_history(|history| {
            let last_message = history
                .iter()
                .rev()
                .filter_map(|e| e.event.as_chat_response())
                .find_map(|r| match r {
                    ChatResponse::Message { message } => Some(message.clone()),
                    _ => None,
                });

            assert!(
                last_message.is_some_and(|m| !m.trim().is_empty()),
                "expected gpt-4o to answer after receiving replayed native reasoning items"
            );
        });

        run_test(PROVIDER, function_name!(), vec![first, second]).await
    }
}

mod classify_stream_error {
    use std::time::Duration;

    use openai_responses::types::response;

    use super::super::classify_stream_error;
    use crate::error::StreamErrorKind;

    fn err(type_: &str, code: Option<&str>, message: &str) -> response::Error {
        response::Error {
            r#type: type_.to_owned(),
            code: code.map(str::to_owned),
            message: message.to_owned(),
            param: None,
        }
    }

    /// The exact in-stream rate-limit payload reported in the field:
    /// `type=tokens, code=rate_limit_exceeded`, with a `try again in 2.398s.`
    /// hint.
    /// This used to surface as a non-retryable `Other` error.
    #[test]
    fn tpm_rate_limit_with_code_is_classified_as_rate_limit() {
        let e = err(
            "tokens",
            Some("rate_limit_exceeded"),
            "Rate limit reached for gpt-5.4 (for limit gpt-5.4-long-context) in \
             organization org-xxx on tokens per min (TPM): Limit 2000000, Used \
             1354056, Requested 725891. Please try again in 2.398s. Visit \
             https://platform.openai.com/account/rate-limits to learn more.",
        );

        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::RateLimit);
        assert_eq!(classified.retry_after, Some(Duration::from_secs(3)));
        assert!(classified.is_retryable());
    }

    #[test]
    fn rate_limit_via_type_field() {
        let e = err("rate_limit_exceeded", None, "too many requests");
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::RateLimit);
        assert!(classified.is_retryable());
    }

    #[test]
    fn insufficient_quota_via_code() {
        let e = err("tokens", Some("insufficient_quota"), "out of credits");
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::InsufficientQuota);
        assert!(!classified.is_retryable());
    }

    /// The exact in-stream overload payload reported in the field:
    /// `type=service_unavailable_error, code=server_is_overloaded`.
    /// This used to surface as a non-retryable `Other` error because the
    /// message has no parseable retry-after hint.
    #[test]
    fn service_unavailable_overload_is_classified_as_transient() {
        let e = err(
            "service_unavailable_error",
            Some("server_is_overloaded"),
            "Our servers are currently overloaded. Please try again later.",
        );

        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::Transient);
        assert!(classified.is_retryable());
    }

    #[test]
    fn overloaded_error_type_is_classified_as_transient() {
        let e = err("overloaded_error", None, "backend overloaded");
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::Transient);
        assert!(classified.is_retryable());
    }

    #[test]
    fn server_error_carries_retry_after_hint() {
        let e = err(
            "server_error",
            None,
            "Upstream hiccup, please try again in 10s.",
        );
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::Transient);
        assert_eq!(classified.retry_after, Some(Duration::from_secs(10)));
    }

    #[test]
    fn unknown_type_with_retry_hint_becomes_transient() {
        let e = err("something_new", None, "Please try again in 5s.");
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::Transient);
        assert_eq!(classified.retry_after, Some(Duration::from_secs(5)));
        assert!(classified.is_retryable());
    }

    #[test]
    fn unknown_type_without_retry_hint_stays_other() {
        let e = err("something_new", None, "unexpected");
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::Other);
        assert_eq!(classified.retry_after, None);
    }

    #[test]
    fn context_window_via_typed_code() {
        let e = err(
            "invalid_request_error",
            Some("context_length_exceeded"),
            "the request is too large",
        );
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::ContextWindowExceeded);
        assert!(!classified.is_retryable());
    }

    /// With no typed signal the message is all there is, so the text heuristic
    /// still catches a window overflow.
    #[test]
    fn context_window_falls_back_to_the_message() {
        let e = err(
            "invalid_request_error",
            None,
            "This model's maximum context length is 8192 tokens.",
        );
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::ContextWindowExceeded);
        assert!(!classified.is_retryable());
    }

    /// A token-per-minute limit whose message reads like a window overflow must
    /// still be a retryable rate limit.
    ///
    /// `code` is authoritative and the message heuristic is only a fallback;
    /// letting the text win would turn a wait-and-retry into a fatal error.
    #[test]
    fn typed_rate_limit_outranks_a_context_window_phrasing() {
        let e = err(
            "tokens",
            Some("rate_limit_exceeded"),
            "Rate limit reached: too many tokens requested. Please try again in 2.398s.",
        );
        let classified = classify_stream_error(e);

        assert_eq!(classified.kind, StreamErrorKind::RateLimit);
        assert_eq!(classified.retry_after, Some(Duration::from_secs(3)));
        assert!(classified.is_retryable());
    }
}

mod model_details {
    use jp_config::providers::llm::LlmProviderConfig;

    use super::super::{Openai, PROVIDER};
    use crate::{
        credential::Credential, error::Error, model::ModelDetails, provider::DynProvider as _,
    };

    fn api_provider() -> Openai {
        let mut config = LlmProviderConfig::default().openai;
        config.base_url = "http://127.0.0.1:1".to_owned();
        config.codex_base_url = "http://127.0.0.1:1".to_owned();
        Openai::with_credential(&config, Credential::ApiKey("sk-test".to_owned()))
    }

    fn subscription_provider() -> Openai {
        let mut config = LlmProviderConfig::default().openai;
        config.base_url = "http://127.0.0.1:1".to_owned();
        config.codex_base_url = "http://127.0.0.1:1".to_owned();
        Openai::with_subscription_credential(&config, "tok-test".to_owned(), "acct-test".to_owned())
    }

    #[tokio::test]
    async fn cataloged_model_resolves_without_network_lookup() {
        let details = api_provider()
            .model_details(&"gpt-5.6-luna".parse().unwrap())
            .await
            .unwrap();

        assert_eq!(details.display_name.as_deref(), Some("GPT-5.6 Luna"));
        assert_eq!(details.context_window, Some(1_050_000));
        assert_eq!(details.subscription, Some(true));
    }

    #[tokio::test]
    async fn unknown_model_returns_empty_details_on_both_routes() {
        let expected = ModelDetails::empty((PROVIDER, "foobarbaz").try_into().unwrap());

        let api = api_provider()
            .model_details(&"foobarbaz".parse().unwrap())
            .await
            .unwrap();
        let sub = subscription_provider()
            .model_details(&"foobarbaz".parse().unwrap())
            .await
            .unwrap();

        assert_eq!(api, expected);
        assert_eq!(sub, expected);
    }

    #[tokio::test]
    async fn api_only_model_is_rejected_on_subscription_only() {
        let api = api_provider()
            .model_details(&"gpt-5.5-pro".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(api.subscription, Some(false));

        let err = subscription_provider()
            .model_details(&"gpt-5.5-pro".parse().unwrap())
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::UnsupportedForCredential(_)),
            "expected UnsupportedForCredential, got {err:?}"
        );
    }
}
