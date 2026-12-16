//! What OpenRouter accepts as a JSON schema.
//!
//! [`convert_tools`] and [`response_format`] build the request's tools and
//! structured output format in OpenRouter's dialect.

use jp_openrouter::types::{
    request::{JsonSchemaFormat, ResponseFormat},
    tool::{Tool, ToolFunction},
};
use jp_tool::ToolDefinition;
use serde_json::{Map, Value};

use crate::{
    decoding::{SchemaDecoders, SchemaDecoding},
    model::ModelDetails,
    provider::openai,
    schema::{Hints, JsonSchemaDialect, SchemaSurface, adapt},
};

/// What OpenRouter accepts for `surface`.
///
/// The upstream that serves a model is not known when the request is built, so
/// schemas follow OpenAI's strict subset, the narrowest of the upstreams that
/// enforce one.
pub(super) fn json_schema_dialect(
    _model: &ModelDetails,
    _surface: SchemaSurface,
) -> JsonSchemaDialect {
    openai::JSON_SCHEMA_DIALECT
}

/// The request's function tools in `dialect`, and the plans decoding their
/// arguments.
pub(super) fn convert_tools(
    tools: Vec<ToolDefinition>,
    dialect: JsonSchemaDialect,
) -> (Vec<Tool>, SchemaDecoders) {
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
            Tool::Function {
                function: ToolFunction {
                    parameters: adapted.schema,
                    name: tool.name,
                    description: tool.docs.schema_description().map(str::to_owned),
                    strict: adapted.strict,
                },
            }
        })
        .collect();
    (tools, decoders)
}

/// The `response_format` asking `model` for a structured answer matching
/// `schema`, and the plan decoding the answer.
pub(super) fn response_format(
    model: &ModelDetails,
    schema: Map<String, Value>,
) -> (ResponseFormat, SchemaDecoding) {
    let adapted = adapt(
        &Value::Object(schema),
        json_schema_dialect(model, SchemaSurface::Output),
        SchemaSurface::Output,
        Hints::Full,
    );

    let format = ResponseFormat::JsonSchema {
        json_schema: JsonSchemaFormat {
            name: "structured_output".to_owned(),
            strict: Some(adapted.strict),
            schema: Value::Object(adapted.schema),
        },
    };
    (format, adapted.decoding)
}
