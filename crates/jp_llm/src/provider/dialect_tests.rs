//! Every provider's dialect, applied to schemas taken from real tools and
//! answers, yields a schema the provider accepts.
//!
//! The checks are the rules each `JsonSchemaDialect` states as data, so a
//! keyword that slips past its allowlist, an object a strict subset leaves
//! open, or a dangling `$ref` fails here for every provider at once.

use jp_tool::schema::follow_pointer;
use serde_json::{Map, Value, json};

use crate::{
    provider::{anthropic, cerebras, google, llamacpp, ollama, openai, vllm},
    schema::{
        Hints, JsonSchemaDialect, Keyword, SchemaSurface, StrictMode, StrictSubset, ToolRoot, adapt,
    },
};

/// A provider's dialect for each surface.
type DialectFor = fn(SchemaSurface) -> JsonSchemaDialect;

/// Each provider's dialect, by name.
const DIALECTS: &[(&str, DialectFor)] = &[
    ("anthropic", anthropic::json_schema_dialect),
    ("cerebras", cerebras::json_schema_dialect),
    ("google", google::json_schema_dialect),
    ("llamacpp", llamacpp::json_schema_dialect),
    ("ollama", ollama::json_schema_dialect),
    ("openai, openrouter", |_| openai::JSON_SCHEMA_DIALECT),
    ("vllm", vllm::json_schema_dialect),
];

/// Schemas in the shapes tools and structured answers declare them, by name.
fn corpus() -> Map<String, Value> {
    serde_json::from_str(include_str!("dialect_corpus.json")).expect("corpus is a JSON object")
}

/// The keys a node in a schema may carry that are themselves schemas, or maps
/// or lists of them.
const SCHEMA_MAPS: &[&str] = &["properties", "$defs", "definitions"];
const SCHEMA_SLOTS: &[&str] = &[
    "items",
    "additionalProperties",
    "anyOf",
    "oneOf",
    "allOf",
    "prefixItems",
    "not",
    "if",
    "then",
    "else",
];

/// Call `visit` on every schema node of `schema`, with its JSON pointer.
fn walk(schema: &Value, path: &str, visit: &mut dyn FnMut(&str, &Map<String, Value>)) {
    let Value::Object(node) = schema else {
        return;
    };
    visit(path, node);

    for key in SCHEMA_MAPS {
        if let Some(Value::Object(schemas)) = node.get(*key) {
            for (name, schema) in schemas {
                walk(schema, &format!("{path}/{key}/{name}"), visit);
            }
        }
    }
    for key in SCHEMA_SLOTS {
        match node.get(*key) {
            Some(Value::Array(schemas)) => {
                for (index, schema) in schemas.iter().enumerate() {
                    walk(schema, &format!("{path}/{key}/{index}"), visit);
                }
            }
            Some(schema) => walk(schema, &format!("{path}/{key}"), visit),
            None => {}
        }
    }
}

fn listed(keywords: &[Keyword], key: &str) -> bool {
    keywords.iter().any(|keyword| keyword.name == key)
}

fn is_object(node: &Map<String, Value>) -> bool {
    match node.get("type") {
        Some(Value::String(type_)) => type_ == "object",
        Some(Value::Array(types)) => types.iter().any(|type_| type_ == "object"),
        _ => false,
    }
}

/// The keywords on `node` that `dialect`, and `subset` when strict, do not
/// take.
fn unlisted_keywords(
    node: &Map<String, Value>,
    dialect: JsonSchemaDialect,
    subset: Option<&StrictSubset>,
) -> Vec<String> {
    let mut broken = vec![];
    for key in node.keys().map(String::as_str) {
        if key == "description" {
            continue;
        }
        if matches!(key, "$schema" | "$comment") {
            broken.push(format!("carries `{key}`"));
        }
        if subset.is_some_and(|subset| !listed(subset.keywords, key)) {
            broken.push(format!("`{key}` is outside the strict subset"));
        }
        if dialect
            .keywords
            .is_some_and(|keywords| !listed(keywords, key))
        {
            broken.push(format!("`{key}` is outside the dialect's keywords"));
        }
    }
    broken
}

/// The shapes `subset` requires of a strict node that `node` lacks.
fn unstrict_shapes(node: &Map<String, Value>, subset: &StrictSubset) -> Vec<String> {
    let mut broken = vec![];
    if subset.inline_ref_siblings && node.contains_key("$ref") && node.len() > 1 {
        broken.push("`$ref` has siblings".to_owned());
    }
    if is_object(node) && node.get("additionalProperties") != Some(&Value::Bool(false)) {
        broken.push("a strict object is left open".to_owned());
    }

    let Some(Value::Object(properties)) = node.get("properties") else {
        return broken;
    };
    let required: Vec<&str> = node
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if subset.all_required
        && properties
            .keys()
            .any(|name| !required.contains(&name.as_str()))
    {
        broken.push("a property is not required".to_owned());
    }
    broken
}

/// Every rule `dialect` states that `sent`, adapted for `surface`, breaks.
fn broken_rules(
    dialect: JsonSchemaDialect,
    surface: SchemaSurface,
    sent: &Value,
    strict: bool,
) -> Vec<String> {
    let subset = match dialect.strict {
        StrictMode::Subset(subset) if strict => Some(subset),
        _ => None,
    };

    let mut broken = vec![];
    walk(sent, "", &mut |path, node| {
        let mut found = unlisted_keywords(node, dialect, subset);
        if let Some(Value::String(pointer)) = node.get("$ref")
            && follow_pointer(pointer, sent).is_none()
        {
            found.push(format!("`$ref` {pointer} resolves to nothing"));
        }
        if let Some(subset) = subset {
            found.extend(unstrict_shapes(node, subset));
        }
        broken.extend(found.into_iter().map(|rule| format!("{path}: {rule}")));
    });

    if surface == SchemaSurface::Tool
        && dialect.tool_root == ToolRoot::Normalized
        && (sent.get("type") != Some(&json!("object"))
            || !sent.get("properties").is_some_and(Value::is_object))
    {
        broken.push("the tool root is not an object with properties".to_owned());
    }

    broken
}

#[test]
fn every_dialect_yields_schemas_its_provider_accepts() {
    let mut broken = vec![];
    for (provider, dialect_for) in DIALECTS {
        for surface in [SchemaSurface::Tool, SchemaSurface::Output] {
            let dialect = dialect_for(surface);
            let hints = match surface {
                SchemaSurface::Tool => Hints::Capped,
                SchemaSurface::Output => Hints::Full,
            };
            for (name, schema) in &corpus() {
                let adapted = adapt(schema, dialect, surface, hints);
                let sent = Value::Object(adapted.schema);
                for rule in broken_rules(dialect, surface, &sent, adapted.strict) {
                    broken.push(format!("{provider} {surface:?} {name}: {rule}"));
                }
            }
        }
    }

    assert!(broken.is_empty(), "{}", broken.join("\n"));
}

/// The check finds what it looks for: a schema sent past a dialect's rules
/// without adapting breaks them.
#[test]
fn the_check_catches_an_unadapted_schema() {
    let schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": { "n": { "oneOf": [{ "type": "number" }, { "type": "string" }] } }
    });

    let broken = broken_rules(
        openai::JSON_SCHEMA_DIALECT,
        SchemaSurface::Output,
        &schema,
        true,
    );

    assert_eq!(broken, vec![
        ": carries `$schema`",
        ": `$schema` is outside the strict subset",
        ": a strict object is left open",
        ": a property is not required",
        "/properties/n: `oneOf` is outside the strict subset",
    ]);
}
