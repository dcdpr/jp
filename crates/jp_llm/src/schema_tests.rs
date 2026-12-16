use serde_json::json;

use super::*;
use crate::provider::openai::JSON_SCHEMA_DIALECT as OPENAI;

const GRAMMAR: JsonSchemaDialect = JsonSchemaDialect::new(StrictMode::Grammar);

/// A subset that keeps optional properties and approximates what it cannot
/// express, the way a provider without an unstrict mode for structured output
/// has to.
const APPROXIMATE: StrictSubset = StrictSubset {
    keywords: &[
        Keyword::any("type"),
        Keyword::any("properties"),
        Keyword::any("required"),
        Keyword::any("additionalProperties"),
        Keyword::any("anyOf"),
    ],
    all_required: false,
    inline_ref_siblings: false,
};

/// The optional `tags` gains the `null` that stands for omitting it, and the
/// plan removes that `null` again.
#[test]
fn an_output_inside_the_subset_is_rewritten_with_its_decoding() {
    let adapted = adapt(
        &json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["title"]
        }),
        OPENAI,
        SchemaSurface::Output,
        Hints::Full,
    );

    assert!(adapted.strict);
    assert_eq!(
        Value::Object(adapted.schema),
        json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "tags": {
                    "anyOf": [
                        { "type": "array", "items": { "type": "string" } },
                        { "type": "null" }
                    ]
                }
            },
            "required": ["title", "tags"],
            "additionalProperties": false
        })
    );
    assert_eq!(adapted.decoding.root.omit_null, vec!["tags".to_owned()]);
}

#[test]
fn an_output_outside_the_subset_is_sent_as_declared() {
    let schema = json!({
        "type": "object",
        "properties": { "meta": { "type": "object" } }
    });

    let adapted = adapt(&schema, OPENAI, SchemaSurface::Output, Hints::Full);

    assert!(!adapted.strict);
    assert_eq!(Value::Object(adapted.schema), schema);
    assert!(adapted.decoding.is_empty());
}

/// The allowlist decides what reaches the provider: a keyword the subset does
/// not list becomes a hint the model still reads, and the schema stays strict.
#[test]
fn a_keyword_outside_the_subset_becomes_a_hint_and_stays_strict() {
    let adapted = adapt(
        &json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The record.",
                    "if": { "minLength": 3 },
                    "then": { "pattern": "^x" }
                }
            },
            "required": ["id"]
        }),
        OPENAI,
        SchemaSurface::Tool,
        Hints::Full,
    );

    assert!(adapted.strict);
    assert_eq!(
        adapted.schema["properties"]["id"],
        json!({
            "type": "string",
            "description": "The record.\n\n{if: {\"minLength\":3}, then: {\"pattern\":\"^x\"}}"
        })
    );
}

/// A grammar-compiling server takes what the subset rejects, so nothing is
/// rewritten.
#[test]
fn a_grammar_dialect_sends_the_output_as_declared_and_strict() {
    let schema = json!({
        "type": "object",
        "properties": {
            "price": { "oneOf": [{ "type": "number" }, { "type": "integer" }] }
        }
    });

    let adapted = adapt(&schema, GRAMMAR, SchemaSurface::Output, Hints::Full);

    assert!(adapted.strict);
    assert_eq!(Value::Object(adapted.schema), schema);
}

#[test]
fn an_approximating_subset_keeps_an_overlapping_one_of_strict() {
    let adapted = adapt(
        &json!({
            "type": "object",
            "properties": {
                "n": { "oneOf": [{ "type": "number" }, { "type": "integer" }] }
            }
        }),
        JsonSchemaDialect::new(StrictMode::Subset(&APPROXIMATE)),
        SchemaSurface::Output,
        Hints::Full,
    );

    assert!(adapted.strict);
    assert_eq!(
        Value::Object(adapted.schema),
        json!({
            "type": "object",
            "properties": {
                "n": {
                    "anyOf": [{ "type": "number" }, { "type": "integer" }],
                    "description": "Exactly one of the `anyOf` alternatives must match."
                }
            },
            "additionalProperties": false
        })
    );
}

#[test]
fn a_normalized_tool_root_is_an_open_object_when_unstrict() {
    let adapted = adapt(
        &json!({}),
        JsonSchemaDialect {
            tool_root: ToolRoot::Normalized,
            ..JsonSchemaDialect::new(StrictMode::Unavailable)
        },
        SchemaSurface::Tool,
        Hints::Full,
    );

    assert!(!adapted.strict);
    assert_eq!(
        Value::Object(adapted.schema),
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": true
        })
    );
}

#[test]
fn a_closed_tool_root_keeps_an_explicit_additional_properties() {
    let dialect = JsonSchemaDialect {
        tool_root: ToolRoot::Closed,
        ..JsonSchemaDialect::new(StrictMode::Unavailable)
    };

    let closed = adapt(
        &json!({ "type": "object" }),
        dialect,
        SchemaSurface::Tool,
        Hints::Full,
    );
    let map = adapt(
        &json!({ "type": "object", "additionalProperties": { "type": "string" } }),
        dialect,
        SchemaSurface::Tool,
        Hints::Full,
    );

    assert_eq!(closed.schema["additionalProperties"], json!(false));
    assert_eq!(
        map.schema["additionalProperties"],
        json!({ "type": "string" })
    );
}

#[test]
fn inlined_references_leave_no_definitions() {
    let adapted = adapt(
        &json!({
            "type": "object",
            "properties": { "kind": { "$ref": "#/$defs/Kind" } },
            "$defs": { "Kind": { "type": "string", "enum": ["a"] } }
        }),
        JsonSchemaDialect {
            references: References::Inline,
            ..JsonSchemaDialect::new(StrictMode::Unavailable)
        },
        SchemaSurface::Tool,
        Hints::Full,
    );

    assert_eq!(
        Value::Object(adapted.schema),
        json!({
            "type": "object",
            "properties": { "kind": { "type": "string", "enum": ["a"] } }
        })
    );
}
