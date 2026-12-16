//! The vLLM provider: a self-hosted server that speaks the OpenAI-compatible
//! `/v1/chat/completions` dialect and checks a Bearer token.

use std::{future, time::Duration};

use base64::Engine as _;
use jp_attachment::AttachmentContent;
use jp_config::{
    model::{
        id::{ModelIdConfig, Name, ProviderId},
        parameters::{ParametersConfig, ReasoningConfig, ReasoningEffort},
    },
    providers::llm::vllm::VllmConfig,
};
use jp_conversation::thread::text_attachments_to_xml;
use reqwest::header::{self, HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{debug, trace, warn};

use super::{
    EventStream, ModelDetails,
    lookup::find_listed,
    openai_compat::{
        TOOL_DIALECT, assemble_event_stream, convert_events, convert_tool_choice, convert_tools,
        event_source, response_format,
    },
    trace_to_tmpfile,
};
use crate::{
    decoding::SchemaDecoders,
    error::Error,
    provider::Provider,
    query::ChatQuery,
    schema::{JsonSchemaDialect, Keyword, SchemaSurface, StrictMode},
    stream::with_tool_call_keepalive,
};

static PROVIDER: ProviderId = ProviderId::Vllm;

/// The string `format` values guidance compiles into a grammar.
///
/// Guidance rejects the request for any other format, so it goes as a hint.
const GRAMMAR_STRING_FORMATS: &[&str] = &[
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
    "uri",
];

/// The keywords vLLM's structured output enforces.
///
/// vLLM's default `auto` backend hands a schema xgrammar cannot compile to
/// guidance, so this is guidance's list; any other keyword goes as a hint.
/// A server configured for xgrammar alone enforces less.
///
/// See:
///
/// - <https://docs.vllm.ai/en/latest/features/structured_outputs.html>
/// - <https://github.com/guidance-ai/llguidance/blob/main/docs/json_schema.md>
const GRAMMAR_KEYWORDS: &[Keyword] = &[
    Keyword::any("type"),
    Keyword::any("title"),
    Keyword::any("enum"),
    Keyword::any("const"),
    Keyword::any("anyOf"),
    Keyword::any("oneOf"),
    Keyword::any("allOf"),
    Keyword::any("$ref"),
    Keyword::any("$defs"),
    Keyword::any("definitions"),
    Keyword::any("properties"),
    Keyword::any("required"),
    Keyword::any("additionalProperties"),
    Keyword::any("patternProperties"),
    Keyword::any("minProperties"),
    Keyword::any("maxProperties"),
    Keyword::any("items"),
    Keyword::any("prefixItems"),
    Keyword::any("minItems"),
    Keyword::any("maxItems"),
    Keyword::any("minLength"),
    Keyword::any("maxLength"),
    Keyword::any("pattern"),
    Keyword::when("format", |value| {
        value
            .as_str()
            .is_some_and(|format| GRAMMAR_STRING_FORMATS.contains(&format))
    }),
    Keyword::any("minimum"),
    Keyword::any("maximum"),
    Keyword::any("exclusiveMinimum"),
    Keyword::any("exclusiveMaximum"),
    Keyword::any("multipleOf"),
];

/// What vLLM accepts for `surface`.
///
/// A structured output schema is compiled into a grammar within
/// [`GRAMMAR_KEYWORDS`].
pub(super) const fn json_schema_dialect(surface: SchemaSurface) -> JsonSchemaDialect {
    match surface {
        SchemaSurface::Tool => TOOL_DIALECT,
        SchemaSurface::Output => JsonSchemaDialect {
            keywords: Some(GRAMMAR_KEYWORDS),
            ..JsonSchemaDialect::new(StrictMode::Grammar)
        },
    }
}

/// How often to inject a synthetic keep-alive while a tool call is streaming.
///
/// Stays below the enforced minimum `stream_idle_timeout_secs` (10s) so the
/// heartbeat always lands before the idle window elapses if the model pauses
/// between argument chunks.
const TOOL_CALL_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct Vllm {
    client: reqwest::Client,
    base_url: String,
}

impl Provider for Vllm {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails, Error> {
        let id: ModelIdConfig = (PROVIDER, name.as_ref()).try_into()?;

        Ok(find_listed(&id, self.models())
            .await
            .unwrap_or_else(|| ModelDetails::empty(id)))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, Error> {
        self.client
            .get(format!("{}/v1/models", self.base_url))
            .send()
            .await?
            .error_for_status()?
            .json::<VllmModelList>()
            .await?
            .data
            .iter()
            .map(map_model)
            .collect::<Result<_, _>>()
    }

    fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> impl Future<Output = Result<EventStream, Error>> + Send {
        future::ready(self.open_stream(model, query))
    }
}

impl Vllm {
    /// Build the chat completion request and open its event stream.
    fn open_stream(&self, model: &ModelDetails, query: ChatQuery) -> Result<EventStream, Error> {
        debug!(model = %model.id.name, "Starting vLLM chat completion stream.");

        let (body, is_structured, decoders) = create_request(model, query)?;

        trace!(
            request = %trace_to_tmpfile("jp-vllm-request", &body),
            "Request payload."
        );

        let request = self
            .client
            .post(format!("{}/v1/chat/completions", self.base_url))
            .header("content-type", "application/json")
            .json(&body);

        let es = event_source(request)?;

        Ok(decoders.attach(with_tool_call_keepalive(
            assemble_event_stream(es, "vllm", is_structured),
            TOOL_CALL_KEEPALIVE_INTERVAL,
        )))
    }
}

/// Build the JSON request body for the vLLM `/v1/chat/completions` endpoint.
///
/// Returns the request, structured-output flag, and tool argument decoding
/// plans.
fn create_request(
    model: &ModelDetails,
    query: ChatQuery,
) -> Result<(Value, bool, SchemaDecoders), Error> {
    let ChatQuery {
        thread,
        tools,
        tool_choice,
        ..
    } = query;

    let structured_schema = thread.events.schema();

    let is_structured = structured_schema.is_some();
    let config = thread.events.config()?;
    let parameters = &config.assistant.model.parameters;
    let slug = model.id.name.to_string();

    let parts = thread.into_parts();

    let mut system_parts = parts.system_parts;
    if let Some(xml) = text_attachments_to_xml(&parts.attachments)? {
        system_parts.push(xml);
    }

    // vLLM renders the request through the served model's own chat template,
    // and several of those templates reject a system message that isn't the
    // first message. Joining the parts keeps every served model reachable
    // regardless of its template.
    let mut messages: Vec<Value> = if system_parts.is_empty() {
        vec![]
    } else {
        vec![json!({ "role": "system", "content": system_parts.join("\n\n") })]
    };

    // Prepend binary image attachments as a user message with image_url
    // content blocks (OpenAI chat completions format).
    let image_blocks: Vec<_> = parts
        .attachments
        .iter()
        .filter_map(|a| match &a.content {
            AttachmentContent::Binary { data, media_type } if media_type.starts_with("image/") => {
                Some(json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!(
                            "data:{media_type};base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(data),
                        ),
                    },
                }))
            }
            AttachmentContent::Binary { media_type, .. } => {
                warn!(
                    source = %a.source,
                    media_type,
                    "Unsupported binary attachment media type for vLLM, skipping."
                );
                None
            }
            AttachmentContent::Text(_) => None,
        })
        .collect();

    if !image_blocks.is_empty() {
        messages.push(json!({
            "role": "user",
            "content": image_blocks,
        }));
    }

    messages.extend(convert_events(parts.events));
    let dialect = json_schema_dialect(SchemaSurface::Tool);
    let (converted_tools, decoders) = convert_tools(tools, &tool_choice, dialect);
    let tool_choice_val = convert_tool_choice(&tool_choice);

    trace!(
        slug,
        messages_size = messages.len(),
        tools_size = converted_tools.len(),
        "Built vLLM request."
    );

    let mut body = json!({
        "model": slug,
        "messages": messages,
        "stream": true,
    });

    apply_reasoning(&mut body, model, parameters);

    if let Some(temperature) = parameters.temperature {
        body["temperature"] = json!(temperature);
    }

    if let Some(top_p) = parameters.top_p {
        body["top_p"] = json!(top_p);
    }

    // vLLM takes `top_k` as a sampling extension to the OpenAI body. Qwen3, the
    // family most often served this way, documents a `top_k` alongside its
    // `top_p`, so leaving it behind changes what the model was tuned for.
    if let Some(top_k) = parameters.top_k {
        body["top_k"] = json!(top_k);
    }

    if let Some(max_tokens) = parameters.max_tokens {
        body["max_tokens"] = json!(max_tokens);
    }

    if !converted_tools.is_empty() {
        body["tools"] = json!(converted_tools);
        body["tool_choice"] = json!(tool_choice_val);
    }

    if let Some(schema) = structured_schema {
        body["response_format"] =
            response_format(json_schema_dialect(SchemaSurface::Output), schema);
    }

    Ok((body, is_structured, decoders))
}

/// Add the reasoning fields for `parameters` to the request `body`.
///
/// When `parameters.reasoning` is `None`, no reasoning fields are added,
/// leaving thinking to the model's chat template and the server's
/// `--default-chat-template-kwargs`.
///
/// A named effort, `off` included, is sent as `reasoning_effort` alone. vLLM
/// rewrites it through `--reasoning-effort-map` and derives the chat template's
/// thinking switch from the result, but only when the request does not set that
/// switch itself, so no kwarg accompanies it.
/// This needs a vLLM that translates the effort (vllm-project/vllm#43401, May
/// 2026); older releases reject `none`, `minimal`, `xhigh`, and `max`.
///
/// `auto` and a token count name no effort for the server to translate, so they
/// turn thinking on through chat template kwargs.
/// Templates disagree on the kwarg's name: Qwen3's reads `enable_thinking`, and
/// the `DeepSeek` V3.1 family's reads `thinking`.
/// Both are sent, and a template ignores the one it does not declare.
fn apply_reasoning(body: &mut Value, model: &ModelDetails, parameters: &ParametersConfig) {
    let effort = match parameters.reasoning {
        Some(ReasoningConfig::Off) => ReasoningEffort::None,
        reasoning => match model.custom_reasoning_config(reasoning, model.max_output_tokens) {
            Some(custom) => custom.effort,
            None => return,
        },
    };

    let effort = match effort {
        ReasoningEffort::None => "none",
        ReasoningEffort::Xlow => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
        ReasoningEffort::Max => "max",
        ReasoningEffort::Auto => {
            body["chat_template_kwargs"] = thinking_on();
            return;
        }
        ReasoningEffort::Absolute(tokens) => {
            body["thinking_token_budget"] = json!(tokens);
            body["chat_template_kwargs"] = thinking_on();
            return;
        }
    };

    body["reasoning_effort"] = json!(effort);
}

/// The chat template kwargs that switch thinking on, under every name a served
/// template is known to read.
fn thinking_on() -> Value {
    json!({ "enable_thinking": true, "thinking": true })
}

/// A `/v1/models` listing from vLLM.
///
/// vLLM serves the OpenAI shape and adds `max_model_len` per entry, which is
/// the context window the server was launched with.
#[derive(Debug, Deserialize)]
struct VllmModelList {
    #[serde(default)]
    data: Vec<VllmModel>,
}

#[derive(Debug, Deserialize)]
struct VllmModel {
    id: String,

    /// The served context window.
    ///
    /// Absent on servers that omit the vLLM extension fields.
    #[serde(default)]
    max_model_len: Option<u32>,
}

/// Map a vLLM model listing entry to model details.
///
/// The id keeps its full form, for example `Qwen/Qwen3-8B`, because vLLM
/// accepts only that form in a request.
fn map_model(model: &VllmModel) -> Result<ModelDetails, Error> {
    Ok(ModelDetails {
        id: (PROVIDER, model.id.as_str()).try_into()?,
        display_name: None,
        context_window: model.max_model_len,
        // vLLM reports no generation ceiling; it is bounded by the served
        // context rather than a per-model limit.
        max_output_tokens: None,
        // Reasoning is a server-launch concern for vLLM, selected with
        // `--reasoning-parser` rather than reported per model, so support stays
        // unknown and an explicit request is passed through.
        reasoning: None,
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    })
}

impl TryFrom<&VllmConfig> for Vllm {
    type Error = Error;

    fn try_from(config: &VllmConfig) -> Result<Self, Self::Error> {
        let (api_key, _) =
            super::api_key_chain::resolve("vllm", &config.auth, &config.api_key_env)?;

        let client = reqwest::Client::builder()
            .default_headers(HeaderMap::from_iter([(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|_| Error::InvalidResponse("invalid API key".into()))?,
            )]))
            .build()?;

        Ok(Vllm {
            client,
            base_url: config.base_url.clone(),
        })
    }
}

#[cfg(test)]
pub(super) mod tests;
