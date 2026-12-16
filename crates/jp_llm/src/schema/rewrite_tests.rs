use serde_json::json;

use super::*;

const KEYWORDS: &[Keyword] = &[
    Keyword::any("type"),
    Keyword::any("properties"),
    Keyword::when("minItems", |value| value.as_u64().is_some_and(|n| n <= 1)),
];

#[test]
fn unlisted_keywords_become_a_hint_on_their_node() {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "tags": {
                "type": "array",
                "description": "Labels.",
                "minItems": 2,
                "uniqueItems": true
            },
            "name": { "type": "string", "minItems": 1 }
        }
    });

    restrict_keywords(&mut schema, KEYWORDS, Hints::Full);

    assert_eq!(
        schema,
        json!({
            "type": "object",
            "properties": {
                "tags": {
                    "type": "array",
                    "description": "Labels.\n\n{minItems: 2, uniqueItems: true}"
                },
                "name": { "type": "string", "minItems": 1 }
            }
        })
    );
}

/// A property named like a keyword is a name, not a keyword.
#[test]
fn property_names_are_not_keywords() {
    let mut schema = json!({
        "type": "object",
        "properties": { "pattern": { "type": "string" } }
    });
    let expected = schema.clone();

    restrict_keywords(&mut schema, KEYWORDS, Hints::Full);

    assert_eq!(schema, expected);
}

/// A keyword scoped to a type holds only on a node of that type.
#[test]
fn a_type_scoped_keyword_becomes_a_hint_on_other_types() {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "count": { "type": "integer", "minimum": 1 },
            "ratio": { "type": ["number", "null"], "minimum": 0 }
        }
    });

    restrict_keywords(
        &mut schema,
        &[
            Keyword::any("type"),
            Keyword::any("properties"),
            Keyword::on("minimum", &["integer"]),
        ],
        Hints::Full,
    );

    assert_eq!(
        schema,
        json!({
            "type": "object",
            "properties": {
                "count": { "type": "integer", "minimum": 1 },
                "ratio": { "type": ["number", "null"], "description": "{minimum: 0}" }
            }
        })
    );
}

/// A union beside a `type` is one some providers ignore; one on a node without
/// a `type` stays.
#[test]
fn an_untyped_keyword_becomes_a_hint_beside_a_type() {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "either": { "anyOf": [{ "type": "string" }, { "type": "integer" }] }
        },
        "anyOf": [{ "required": ["either"] }]
    });

    restrict_keywords(
        &mut schema,
        &[
            Keyword::any("type"),
            Keyword::any("properties"),
            Keyword::any("required"),
            Keyword::untyped("anyOf"),
        ],
        Hints::Full,
    );

    assert_eq!(
        schema,
        json!({
            "type": "object",
            "properties": {
                "either": { "anyOf": [{ "type": "string" }, { "type": "integer" }] }
            },
            "description": "{anyOf: [{\"required\":[\"either\"]}]}"
        })
    );
}

/// A tool's schema is sent on every request, so a long constraint is named
/// without its value; a short one stays whole.
#[test]
fn a_long_hint_is_named_without_its_value() {
    let not = json!({ "properties": { "mode": { "const": "archive" }, "target": { "const": "all" } }, "required": ["mode", "target"] });
    let mut schema = json!({
        "type": "object",
        "description": "Options.",
        "pattern": "^x$",
        "not": not
    });

    restrict_keywords(&mut schema, &[Keyword::any("type")], Hints::Capped);

    assert_eq!(
        schema,
        json!({
            "type": "object",
            "description": "Options.\n\n{pattern: \"^x$\", not}"
        })
    );
}

/// A keyword moved into a hint quotes the source subschema, not one already
/// rewritten for the provider.
#[test]
fn a_hinted_subschema_keeps_its_source_value() {
    let mut schema = json!({ "type": "string", "not": { "const": "x" } });

    restrict_keywords(&mut schema, &[Keyword::any("type")], Hints::Full);

    assert_eq!(
        schema,
        json!({ "type": "string", "description": "{not: {\"const\":\"x\"}}" })
    );
}

/// A structured response's schema is sent once, and the model cannot look it up
/// while answering, so every hint stays whole.
#[test]
fn a_full_hint_keeps_a_long_value() {
    let long = "x".repeat(120);
    let mut schema = json!({ "type": "string", "examples": [long] });

    restrict_keywords(&mut schema, &[Keyword::any("type")], Hints::Full);

    assert_eq!(
        schema["description"],
        json!(format!("{{examples: [\"{long}\"]}}"))
    );
}

/// A title that only spells out its property's or definition's name tells the
/// model nothing the name does not; one that says more stays.
#[test]
fn noise_and_restated_titles_are_dropped() {
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Recipe",
        "type": "object",
        "properties": {
            "prep_time": { "title": "Prep Time", "type": "integer", "$comment": "minutes" },
            "servings": { "title": "Number of plates", "type": "integer" }
        },
        "$defs": { "CountryInfo": { "title": "CountryInfo", "type": "string" } }
    });

    drop_noise(&mut schema);

    assert_eq!(
        schema,
        json!({
            "title": "Recipe",
            "type": "object",
            "properties": {
                "prep_time": { "type": "integer" },
                "servings": { "title": "Number of plates", "type": "integer" }
            },
            "$defs": { "CountryInfo": { "type": "string" } }
        })
    );
}

#[test]
fn primitive_values_exclude_arrays_and_objects() {
    assert!(is_primitive(&json!("a")));
    assert!(is_primitive(&json!(1)));
    assert!(is_primitive(&json!(true)));
    assert!(is_primitive(&json!(null)));
    assert!(!is_primitive(&json!([1])));
    assert!(!is_primitive(&json!({ "a": 1 })));

    assert!(is_primitive_list(&json!([1, "two", null])));
    assert!(!is_primitive_list(&json!([1, ["two"]])));
    assert!(!is_primitive_list(&json!("low")));
}

#[test]
fn const_becomes_a_single_value_enum_at_any_depth() {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "kind": { "const": "a" },
            "rest": { "additionalProperties": { "const": 1 } }
        }
    });

    const_as_enum(&mut schema);

    assert_eq!(
        schema,
        json!({
            "type": "object",
            "properties": {
                "kind": { "enum": ["a"] },
                "rest": { "additionalProperties": { "enum": [1] } }
            }
        })
    );
}
