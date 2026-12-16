//! What OpenAI's API accepts as a JSON schema.
//!
//! Tools and structured output share one dialect: OpenAI's strict subset,
//! falling back to unstrict for a schema strict mode cannot hold, such as one
//! with an open object.
//! OpenRouter and servers speaking the OpenAI-compatible API reuse it for the
//! schemas they send strict.
//! [`convert_tools`] and [`text_format`] build the request's tools and
//! structured output format in that dialect.

use jp_tool::ToolDefinition;
use openai_responses::types;
use serde_json::{Map, Value};

use crate::{
    decoding::{SchemaDecoders, SchemaDecoding},
    model::ModelDetails,
    schema::{
        Hints, JsonSchemaDialect, Keyword, SchemaSurface, StrictMode, StrictSubset, ToolRoot, adapt,
    },
};

/// The `format` values OpenAI's strict mode accepts on a string.
const STRICT_STRING_FORMATS: &[&str] = &[
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
];

/// The JSON Schema subset OpenAI's strict mode accepts, for tools and
/// structured output alike.
///
/// Every property must be required, and a `$ref` must stand alone.
///
/// See:
///
/// - <https://platform.openai.com/docs/guides/structured-outputs#supported-schemas>
/// - <https://platform.openai.com/docs/guides/structured-outputs#some-type-specific-keywords-are-not-yet-supported>
pub(crate) const STRICT_SUBSET: StrictSubset = StrictSubset {
    keywords: &[
        Keyword::any("type"),
        Keyword::any("title"),
        Keyword::any("default"),
        Keyword::any("enum"),
        Keyword::any("const"),
        Keyword::any("anyOf"),
        Keyword::any("$ref"),
        Keyword::any("$defs"),
        Keyword::any("definitions"),
        Keyword::any("properties"),
        Keyword::any("required"),
        Keyword::any("additionalProperties"),
        Keyword::any("items"),
        Keyword::any("minItems"),
        Keyword::any("maxItems"),
        Keyword::any("minLength"),
        Keyword::any("maxLength"),
        Keyword::any("pattern"),
        Keyword::when("format", |value| {
            value
                .as_str()
                .is_some_and(|format| STRICT_STRING_FORMATS.contains(&format))
        }),
        Keyword::any("minimum"),
        Keyword::any("maximum"),
        Keyword::any("exclusiveMinimum"),
        Keyword::any("exclusiveMaximum"),
        Keyword::any("multipleOf"),
    ],
    all_required: true,
    inline_ref_siblings: true,
};

/// What OpenAI's API accepts, for tools and structured output alike.
pub(crate) const JSON_SCHEMA_DIALECT: JsonSchemaDialect = JsonSchemaDialect {
    tool_root: ToolRoot::Normalized,
    ..JsonSchemaDialect::new(StrictMode::Subset(&STRICT_SUBSET))
};

/// What OpenAI's API accepts for `surface`.
pub(super) fn json_schema_dialect(
    _model: &ModelDetails,
    _surface: SchemaSurface,
) -> JsonSchemaDialect {
    JSON_SCHEMA_DIALECT
}

/// The request's function tools in `dialect`, and the plans decoding their
/// arguments.
pub(super) fn convert_tools(
    tools: Vec<ToolDefinition>,
    dialect: JsonSchemaDialect,
) -> (Vec<types::Tool>, SchemaDecoders) {
    let mut decoders = SchemaDecoders::default();
    let tools = tools
        .into_iter()
        .map(|tool| {
            let adapted = adapt(
                &tool.parameters,
                dialect,
                SchemaSurface::Tool,
                Hints::Capped,
            );
            decoders.insert(&tool.name, adapted.decoding);

            types::Tool::Function {
                name: tool.name,
                strict: adapted.strict,
                description: tool.docs.schema_description().map(str::to_owned),
                parameters: adapted.schema.into(),
            }
        })
        .collect();
    (tools, decoders)
}

/// The `text.format` asking `model` for a structured answer matching `schema`,
/// and the plan decoding the answer.
pub(super) fn text_format(
    model: &ModelDetails,
    schema: Map<String, Value>,
) -> (types::TextFormat, SchemaDecoding) {
    let adapted = adapt(
        &Value::Object(schema),
        json_schema_dialect(model, SchemaSurface::Output),
        SchemaSurface::Output,
        Hints::Full,
    );

    let format = types::TextFormat::JsonSchema {
        schema: Value::Object(adapted.schema),
        description: "Structured output".to_owned(),
        name: "structured_output".to_owned(),
        strict: Some(adapted.strict),
    };
    (format, adapted.decoding)
}
