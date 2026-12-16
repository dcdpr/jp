use std::{collections::HashMap, sync::LazyLock, time::Duration};

use futures::{Stream, StreamExt as _, future, stream};
use jp_config::{
    assistant::tool_choice::ToolChoice,
    model::{
        id::{ModelIdConfig, Name, ProviderId},
        parameters::{ReasoningConfig, ReasoningEffort, ServiceTier},
    },
    providers::llm::cerebras::CerebrasConfig,
};
use jp_conversation::{
    ConversationStream,
    event::{ChatResponse, EventKind, ToolCallResponse},
    thread::text_attachments_to_xml,
};
use jp_tool::ToolDefinition;
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest_eventsource::Event as SseEvent;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tracing::{debug, trace, warn};

use super::{
    EventStream, ModelDetails, Provider,
    lookup::find_listed,
    openai_compat::{event_source, merge_consecutive_assistant_messages, parse_chunk},
};
use crate::{
    error::{Error, Result, StreamError, StreamErrorKind},
    event::{Event, FinishReason},
    model::{
        ModelDeprecation, ReasoningDetails,
        catalog::{Catalog, Entry},
    },
    provider::trace_to_tmpfile,
    query::ChatQuery,
    schema::{
        Hints, JsonSchemaDialect, Keyword, SchemaSurface, StrictMode, StrictSubset, ToolRoot,
        adapt, is_primitive,
    },
    stream::with_tool_call_keepalive,
};

static PROVIDER: ProviderId = ProviderId::Cerebras;

/// How often to inject a synthetic keep-alive while a tool call is streaming.
///
/// Stays below the enforced minimum `stream_idle_timeout_secs` (10s) so the
/// heartbeat always lands before the idle window elapses if the model pauses
/// between argument chunks.
const TOOL_CALL_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct Cerebras {
    client: reqwest::Client,
    base_url: String,
}

impl Provider for Cerebras {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails> {
        let id: ModelIdConfig = (PROVIDER, name.as_ref()).try_into()?;

        find_listed(&id, self.models())
            .await
            .map_or_else(|| map_model(name.as_ref()), Ok)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>> {
        let response: ModelsResponse = self
            .client
            .get(format!("{}/v1/models", self.base_url))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        // The authenticated endpoint is the source of truth for which models
        // this key can reach, including private or preview listings. The public
        // catalog then supplies the metadata it omits.
        let catalog = fetch_public_catalog(&self.client, &self.base_url).await;

        let mut models: Vec<ModelDetails> = response
            .data
            .into_iter()
            .map(|m| map_model_with_catalog(&m.id, catalog.get(&m.id)))
            .collect::<Result<_>>()?;

        models.sort_by(|a, b| a.id.cmp(&b.id));

        Ok(models)
    }

    fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> impl Future<Output = Result<EventStream>> + Send {
        future::ready(self.open_stream(model, query))
    }
}

impl Cerebras {
    /// Build the chat completion request and open its event stream.
    fn open_stream(&self, model: &ModelDetails, query: ChatQuery) -> Result<EventStream> {
        debug!(
            model = %model.id.name,
            "Starting Cerebras chat completion stream."
        );

        let (body, is_structured) = create_request(model, query)?;

        debug!(stream = true, "Cerebras chat completion stream request.");
        trace!(
            request = %trace_to_tmpfile("jp-cerebras-request", &body),
            "Request payload."
        );

        let request = self
            .client
            .post(format!("{}/v1/chat/completions", self.base_url))
            .header("content-type", "application/json")
            .json(&body);

        let es = event_source(request)?;

        Ok(with_tool_call_keepalive(
            assemble_event_stream(es, is_structured),
            TOOL_CALL_KEEPALIVE_INTERVAL,
        ))
    }
}

/// Assemble the provider-agnostic event stream from a raw SSE event source.
fn assemble_event_stream<S>(events: S, is_structured: bool) -> EventStream
where
    S: Stream<Item = std::result::Result<SseEvent, reqwest_eventsource::Error>> + Send + 'static,
{
    let mut state = StreamState {
        tool_call_indices: Vec::new(),
        reasoning_flushed: false,
        message_flushed: false,
        finished: false,
        finish_reason: None,
        is_structured,
    };

    let mut seen_error = false;
    events
        .take_while(move |event| {
            // Include the first error before stopping: it must reach the
            // handler below to be surfaced (or dropped once finished), and
            // stopping prevents the EventSource from reconnecting after a
            // terminal error.
            let keep = !seen_error;
            if event.is_err() {
                seen_error = true;
            }
            future::ready(keep)
        })
        .then(move |event| {
            let result = handle_sse_event_sync(event, &mut state);
            async move {
                match result {
                    Ok(v) => stream::iter(v).boxed(),
                    Err(e) => {
                        let error = annotate_rate_limit(StreamError::from_eventsource(e).await);
                        stream::iter(vec![Err(error)]).boxed()
                    }
                }
            }
        })
        .flatten()
        .boxed()
}

/// Point a rate limit at the setting that decides how much quota a request
/// reserves.
///
/// Cerebras meters tokens per minute across an organization and takes a
/// request's share when it admits the request, sized at `max_completion_tokens`
/// and capped at 16384 — also the size it assumes when the field is absent.
/// So a one-word answer costs the same quota as a long one, and the ceiling is
/// the only lever the user has.
fn annotate_rate_limit(error: StreamError) -> StreamError {
    if error.kind != StreamErrorKind::RateLimit {
        return error;
    }

    error.with_hint(
        "Cerebras reserves quota when it admits a request: \
         `assistant.model.parameters.max_tokens` tokens, capped at 16384, which is also what it \
         assumes when that setting is unset. Lowering it fits more requests into each minute.",
    )
}

impl TryFrom<&CerebrasConfig> for Cerebras {
    type Error = Error;

    fn try_from(config: &CerebrasConfig) -> Result<Self> {
        let (api_key, _) =
            super::api_key_chain::resolve("cerebras", &config.auth, &config.api_key_env)?;

        let client = reqwest::Client::builder()
            .default_headers(HeaderMap::from_iter([(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|_| Error::InvalidResponse("invalid API key".into()))?,
            )]))
            .build()?;

        Ok(Cerebras {
            client,
            base_url: config.base_url.clone(),
        })
    }
}

#[derive(Debug, serde::Deserialize)]
struct ModelsResponse {
    data: Vec<ModelEntry>,
}

#[derive(Debug, serde::Deserialize)]
struct ModelEntry {
    id: String,
}

/// An entry in the public model catalog.
///
/// The authenticated `/v1/models` endpoint returns ids only; this carries the
/// limits and capabilities alongside them.
#[derive(Debug, Deserialize)]
struct PublicModel {
    id: String,

    #[serde(default)]
    name: Option<String>,

    #[serde(default)]
    limits: PublicLimits,

    #[serde(default)]
    capabilities: PublicCapabilities,

    #[serde(default)]
    deprecated: bool,
}

#[derive(Debug, Default, Deserialize)]
struct PublicLimits {
    #[serde(default)]
    max_context_length: Option<u32>,

    #[serde(default)]
    max_completion_tokens: Option<u32>,
}

/// Capabilities the public catalog reports.
///
/// Each is `None` when the catalog says nothing about it, which is distinct
/// from reporting it as unsupported.
#[derive(Debug, Default, Deserialize)]
struct PublicCapabilities {
    #[serde(default)]
    reasoning: Option<bool>,

    #[serde(default)]
    structured_outputs: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PublicModelsResponse {
    #[serde(default)]
    data: Vec<PublicModel>,
}

/// Fetch the public model catalog, keyed by model id.
///
/// Best effort by design: the catalog is unauthenticated and secondary, so a
/// failure leaves the built-in table in place rather than failing the listing.
async fn fetch_public_catalog(
    client: &reqwest::Client,
    base_url: &str,
) -> HashMap<String, PublicModel> {
    let url = format!("{base_url}/public/v1/models");

    let result = async {
        client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json::<PublicModelsResponse>()
            .await
    }
    .await;

    match result {
        Ok(response) => response
            .data
            .into_iter()
            .map(|model| (model.id.clone(), model))
            .collect(),
        Err(error) => {
            debug!(
                %url,
                %error,
                "Public Cerebras catalog unavailable; using the built-in model table."
            );
            HashMap::new()
        }
    }
}

/// Combine the built-in table with a public catalog entry.
///
/// The catalog supplies token limits, structured output support, deprecation,
/// and whether the model reasons at all.
/// It does not report an effort ladder, so that continues to come from the
/// table.
fn map_model_with_catalog(id: &str, public: Option<&PublicModel>) -> Result<ModelDetails> {
    let mut details = map_model(id)?;

    let Some(public) = public else {
        return Ok(details);
    };

    if let Some(name) = &public.name {
        details.display_name = Some(name.clone());
    }
    if let Some(context) = public.limits.max_context_length {
        details.context_window = Some(context);
    }
    if let Some(output) = public.limits.max_completion_tokens {
        details.max_output_tokens = Some(output);
    }

    if let Some(structured) = public.capabilities.structured_outputs {
        details.structured_output = Some(structured);
    }

    details.deprecated = Some(if public.deprecated {
        ModelDeprecation::deprecated(&"reported as deprecated by the provider", None)
    } else {
        ModelDeprecation::Active
    });

    match public.capabilities.reasoning {
        // The catalog is authoritative on whether the model reasons at all.
        Some(false) => details.reasoning = Some(ReasoningDetails::unsupported()),

        // It reasons, but the catalog reports no effort ladder. Leave support
        // unknown rather than inventing levels.
        Some(true) if details.reasoning.is_none_or(|r| r.is_unsupported()) => {
            details.reasoning = None;
        }

        // Reported as reasoning with a ladder already known, or not reported at
        // all: keep whatever the table said.
        _ => {}
    }

    Ok(details)
}

/// Map a Cerebras model id onto the built-in details.
///
/// An id absent from [`MODEL_OVERRIDES`] maps to empty details, with a warning.
fn map_model(id: &str) -> Result<ModelDetails> {
    if let Some(details) = model_overrides(id) {
        return Ok(details.clone());
    }

    warn!(model = id, "Unknown Cerebras model, using empty details.");
    Ok(ModelDetails::empty((PROVIDER, id).try_into()?))
}

/// Look up the built-in details for `id`.
///
/// `None` for a model absent from [`MODEL_OVERRIDES`].
fn model_overrides(id: &str) -> Option<&'static ModelDetails> {
    MODEL_OVERRIDES.get(id)
}

/// The Cerebras facts the public catalog does not report, chiefly the effort
/// ladder, plus fallback limits for when the catalog is unavailable.
///
/// Context and output limits use paid-tier values.
/// Free-tier users get lower limits enforced server-side.
static MODEL_OVERRIDES: LazyLock<Catalog<ModelDetails>> = LazyLock::new(|| {
    let id = |name: &str| ModelIdConfig::try_from((PROVIDER, name)).unwrap();

    Catalog::new(vec![
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemma-4-31b"),
                display_name: Some("Gemma 4 31B".to_owned()),
                context_window: Some(131_072),
                max_output_tokens: Some(40_960),
                // The public catalog reports that this model reasons but names
                // no effort levels, so support stays unknown rather than
                // inheriting a ladder invented from its siblings. `auto` then
                // omits the effort and lets the server pick, and an explicit
                // `off` still sends `reasoning_effort: "none"`, both of which
                // are recorded as accepted for this model.
                reasoning: None,
                knowledge_cutoff: None,
                deprecated: None,
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gpt-oss-120b"),
                display_name: Some("GPT-OSS 120B".to_owned()),
                context_window: Some(131_072),
                max_output_tokens: Some(40_960),
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: None,
                deprecated: None,
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("zai-glm-4.7"),
                display_name: Some("Zai GLM 4.7".to_owned()),
                context_window: Some(131_072),
                max_output_tokens: Some(40_960),
                // Reasoning is enabled by default; only `none` disables it.
                reasoning: Some(ReasoningDetails::leveled(
                    false, false, false, false, false, false,
                )),
                knowledge_cutoff: None,
                deprecated: None,
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
    ])
});

fn create_request(model: &ModelDetails, query: ChatQuery) -> Result<(Value, bool)> {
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

    // Cerebras applies each model's own chat template, and several of those
    // templates reject a system message that isn't the first message:
    // "System message must be at the beginning." Joining the parts keeps every
    // model reachable regardless of its template.
    let mut messages: Vec<Value> = if system_parts.is_empty() {
        vec![]
    } else {
        vec![json!({ "role": "system", "content": system_parts.join("\n\n") })]
    };

    messages.extend(convert_events(parts.events));

    let converted_tools = convert_tools(tools);
    let tool_choice_val = convert_tool_choice(&tool_choice);

    trace!(
        slug,
        messages_size = messages.len(),
        tools_size = converted_tools.len(),
        "Built Cerebras request."
    );

    // Unknown reasoning support counts as "may reason": without the parsed
    // format, Cerebras returns reasoning inline in `content` wrapped in
    // `<think>` tags, which then leaks into the visible message instead of being
    // recorded as reasoning.
    let reasoning_enabled = model.reasoning.is_none_or(|r| !r.is_unsupported());

    let mut body = json!({
        "model": slug,
        "messages": messages,
        "stream": true,
    });

    // Request parsed reasoning format so reasoning arrives in a separate
    // `reasoning` field rather than mixed into `content` with <think> tags.
    if reasoning_enabled {
        body["reasoning_format"] = json!("parsed");
    }

    if let Some(temperature) = parameters.temperature {
        body["temperature"] = json!(temperature);
    }

    if let Some(top_p) = parameters.top_p {
        body["top_p"] = json!(top_p);
    }

    if let Some(max_tokens) = parameters.max_tokens {
        body["max_completion_tokens"] = json!(max_tokens);
    }

    // Service tiers are only served by dedicated endpoints; a shared endpoint
    // rejects the field, which is why it is sent only when asked for.
    if let Some(tier) = parameters.service_tier.and_then(convert_service_tier) {
        body["service_tier"] = json!(tier);
    }

    // Reasoning effort for gpt-oss-120b and zai-glm-4.7.
    let reasoning = model.custom_reasoning_config(parameters.reasoning, model.max_output_tokens);
    if let Some(r) = &reasoning {
        // `auto` asks for the server's own default rather than a level of our
        // choosing, so it omits the field instead of picking one.
        let effort_str = match r.effort {
            ReasoningEffort::Auto => None,
            ReasoningEffort::Low | ReasoningEffort::Xlow | ReasoningEffort::None => Some("low"),
            ReasoningEffort::Medium | ReasoningEffort::Absolute(_) => Some("medium"),
            ReasoningEffort::High | ReasoningEffort::XHigh | ReasoningEffort::Max => Some("high"),
        };

        if let Some(effort_str) = effort_str {
            body["reasoning_effort"] = json!(effort_str);
        }
    } else if matches!(parameters.reasoning, Some(ReasoningConfig::Off)) {
        // Honour an explicit "off" when the model is known to accept a `none`
        // effort (zai-glm-4.7), and also when support is unknown: a model absent
        // from the table may well accept it, and silently discarding the
        // caller's setting is worse than a provider error. A model known to lack
        // `none` (gpt-oss-120b) omits the field and takes the server default.
        let known_none =
            model.reasoning.and_then(|r| r.lowest_effort()) == Some(ReasoningEffort::None);
        let unknown = model.reasoning.is_none();

        if unknown {
            debug!(
                id = %model.id,
                inferred = true,
                "No reasoning capability reported; honouring the requested `off`."
            );
        }

        if known_none || unknown {
            body["reasoning_effort"] = json!("none");
        }
    }

    if !converted_tools.is_empty() {
        body["tools"] = json!(converted_tools);
        body["tool_choice"] = json!(tool_choice_val);
    }

    if let Some(schema) = structured_schema {
        body["response_format"] = response_format(schema);
    }

    Ok((body, is_structured))
}

/// The JSON Schema subset Cerebras's strict mode accepts.
///
/// Properties may stay optional, and a `$ref` may carry siblings.
/// String `pattern` and `format`, and array `minItems` and `maxItems`, are
/// unsupported; `minLength` and `maxLength` depend on the model, so they are
/// left out too.
///
/// See:
/// <https://inference-docs.cerebras.ai/capabilities/structured-outputs#supported-schemas>
const STRICT_SUBSET: StrictSubset = StrictSubset {
    keywords: &[
        Keyword::any("type"),
        Keyword::any("title"),
        Keyword::any("default"),
        Keyword::any("enum"),
        Keyword::when("const", is_primitive),
        Keyword::any("anyOf"),
        Keyword::any("$ref"),
        Keyword::any("$defs"),
        Keyword::any("definitions"),
        Keyword::any("properties"),
        Keyword::any("required"),
        Keyword::any("additionalProperties"),
        Keyword::any("items"),
        Keyword::any("minimum"),
        Keyword::any("maximum"),
        Keyword::any("exclusiveMinimum"),
        Keyword::any("exclusiveMaximum"),
        Keyword::any("multipleOf"),
    ],
    all_required: false,
    inline_ref_siblings: false,
};

/// What Cerebras accepts for `surface`.
///
/// Tools are sent unstrict.
pub(super) const fn json_schema_dialect(surface: SchemaSurface) -> JsonSchemaDialect {
    match surface {
        SchemaSurface::Tool => JsonSchemaDialect {
            tool_root: ToolRoot::Normalized,
            ..JsonSchemaDialect::new(StrictMode::Unavailable)
        },
        SchemaSurface::Output => JsonSchemaDialect::new(StrictMode::Subset(&STRICT_SUBSET)),
    }
}

/// The `response_format` asking for a structured answer matching `schema`.
fn response_format(schema: Map<String, Value>) -> Value {
    let adapted = adapt(
        &Value::Object(schema),
        json_schema_dialect(SchemaSurface::Output),
        SchemaSurface::Output,
        Hints::Full,
    );

    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "structured_output",
            "schema": adapted.schema,
            "strict": adapted.strict,
        },
    })
}

/// Map a requested tier onto Cerebras's `service_tier` parameter.
fn convert_service_tier(tier: ServiceTier) -> Option<&'static str> {
    match tier {
        ServiceTier::Off => None,
        ServiceTier::Flex => Some("flex"),
        ServiceTier::Standard => Some("default"),
        ServiceTier::Priority => Some("priority"),
    }
}

fn convert_events(events: ConversationStream) -> Vec<Value> {
    let messages = events
        .into_iter()
        .filter_map(|event| match event.into_kind() {
            EventKind::ChatRequest(request) => {
                Some(json!({ "role": "user", "content": request.content }))
            }
            EventKind::ChatResponse(response) => match response {
                ChatResponse::Message { message } => {
                    Some(json!({ "role": "assistant", "content": message }))
                }
                ChatResponse::Reasoning { reasoning } => Some(json!({
                    "role": "assistant",
                    "reasoning": reasoning,
                })),
                ChatResponse::Structured { data } => {
                    Some(json!({ "role": "assistant", "content": data.to_string() }))
                }
            },
            EventKind::ToolCallRequest(request) => Some(json!({
                "role": "assistant",
                "tool_calls": [{
                    "id": request.id,
                    "type": "function",
                    "function": {
                        "name": request.name,
                        "arguments": Value::Object(request.arguments).to_string(),
                    },
                }],
            })),
            EventKind::ToolCallResponse(ToolCallResponse { id, result }) => Some(json!({
                "role": "tool",
                "tool_call_id": id,
                "content": match result {
                    Ok(content) | Err(content) => content,
                },
            })),
            _ => None,
        })
        .collect();

    merge_consecutive_assistant_messages(messages)
}

fn convert_tools(tools: Vec<ToolDefinition>) -> Vec<Value> {
    tools
        .into_iter()
        .map(|tool| {
            let adapted = adapt(
                &tool.parameters,
                json_schema_dialect(SchemaSurface::Tool),
                SchemaSurface::Tool,
                Hints::Capped,
            );
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.docs.schema_description().unwrap_or_default(),
                    "parameters": adapted.schema,
                },
            })
        })
        .collect()
}

fn convert_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!("auto"),
        ToolChoice::None => json!("none"),
        ToolChoice::Required => json!("required"),
        ToolChoice::Function(name) => json!({
            "type": "function",
            "function": { "name": name },
        }),
    }
}

struct StreamState {
    tool_call_indices: Vec<usize>,
    reasoning_flushed: bool,
    /// Tracks whether `Event::flush(1)` (the message/structured index) has
    /// already been emitted in this stream.
    /// Without this gate, the `finish_reason` chunk and the `[DONE]` sentinel
    /// both emit it, producing a spurious second flush that downstream
    /// consumers can misinterpret as a re-dispatch signal.
    message_flushed: bool,
    /// Whether the terminal `Finished` event has been emitted.
    /// Once set, a subsequent stream error is the benign connection close that
    /// follows `[DONE]` and is dropped rather than surfaced to the retry layer.
    finished: bool,
    finish_reason: Option<FinishReason>,
    is_structured: bool,
}

type SseResult =
    std::result::Result<Vec<std::result::Result<Event, StreamError>>, reqwest_eventsource::Error>;

#[expect(clippy::too_many_lines)]
fn handle_sse_event_sync(
    event: std::result::Result<SseEvent, reqwest_eventsource::Error>,
    state: &mut StreamState,
) -> SseResult {
    match event {
        Ok(SseEvent::Open) => Ok(vec![]),
        Ok(SseEvent::Message(msg)) => {
            trace!(event = %msg.data, "Received event from Cerebras API.");

            if msg.data == "[DONE]" {
                let mut events: Vec<std::result::Result<Event, StreamError>> = vec![];

                if !state.reasoning_flushed {
                    events.push(Ok(Event::flush(0)));
                    state.reasoning_flushed = true;
                }
                if !state.message_flushed {
                    events.push(Ok(Event::flush(1)));
                    state.message_flushed = true;
                }
                // Drain any tool call indices that weren't flushed via
                // `finish_reason`. In well-behaved streams this is empty —
                // the safety net guards against a missing `finish_reason`
                // chunk that would otherwise orphan the tool call buffer.
                for index in state.tool_call_indices.drain(..) {
                    events.push(Ok(Event::flush(index)));
                }
                events.push(Ok(Event::Finished(
                    state
                        .finish_reason
                        .take()
                        .unwrap_or(FinishReason::Completed),
                )));
                state.finished = true;
                return Ok(events);
            }

            // An error payload is logged and dropped rather than failing the
            // stream: Cerebras reports every failure it produces as an HTTP
            // status before the stream opens.
            let Ok(Some(chunk)) = parse_chunk(&msg.data, "cerebras") else {
                return Ok(vec![]);
            };

            let mut events = Vec::new();

            for choice in &chunk.choices {
                let delta = &choice.delta;

                // Reasoning via `reasoning` (Cerebras parsed format) or
                // `reasoning_content` (DeepSeek-compatible). Both are
                // deserialized into `reasoning_content` via serde alias.
                if let Some(reasoning) = &delta.reasoning_content
                    && !reasoning.is_empty()
                {
                    events.push(Ok(Event::reasoning(0, reasoning.clone())));
                }

                // Content
                if let Some(content) = &delta.content
                    && !content.is_empty()
                {
                    if !state.reasoning_flushed {
                        events.push(Ok(Event::flush(0)));
                        state.reasoning_flushed = true;
                    }

                    if state.is_structured {
                        events.push(Ok(Event::structured(1, content.clone())));
                    } else {
                        events.push(Ok(Event::message(1, content.clone())));
                    }
                }

                // Tool calls
                if let Some(tool_calls) = &delta.tool_calls {
                    if !state.reasoning_flushed {
                        events.push(Ok(Event::flush(0)));
                        state.reasoning_flushed = true;
                    }

                    for tc in tool_calls {
                        let index = tc.index as usize + 2;

                        if !state.tool_call_indices.contains(&index) {
                            state.tool_call_indices.push(index);
                        }

                        let id = tc.id.clone().unwrap_or_default();
                        let name = tc
                            .function
                            .as_ref()
                            .and_then(|f| f.name.clone())
                            .unwrap_or_default();
                        if !id.is_empty() || !name.is_empty() {
                            events.push(Ok(Event::tool_call_start(index, id, name)));
                        }

                        if let Some(args) =
                            tc.function.as_ref().and_then(|f| f.arguments.as_deref())
                        {
                            events.push(Ok(Event::tool_call_args(index, args)));
                        }
                    }
                }

                // Finish reason
                if let Some(reason) = &choice.finish_reason {
                    if !state.reasoning_flushed {
                        events.push(Ok(Event::flush(0)));
                        state.reasoning_flushed = true;
                    }
                    if !state.message_flushed {
                        events.push(Ok(Event::flush(1)));
                        state.message_flushed = true;
                    }

                    if matches!(reason.as_str(), "tool_calls" | "stop") {
                        for index in state.tool_call_indices.drain(..) {
                            events.push(Ok(Event::flush(index)));
                        }
                    }

                    match reason.as_str() {
                        "length" => {
                            // Active tool-call blocks are structurally
                            // incomplete when the model hits the token
                            // limit. Drop them here so the `[DONE]` safety
                            // net does not commit truncated arguments —
                            // mirrors `EventBuilder::drain` and the Google
                            // provider's MaxTokens behaviour.
                            state.tool_call_indices.clear();
                            state.finish_reason = Some(FinishReason::MaxTokens);
                        }
                        "stop" => state.finish_reason = Some(FinishReason::Completed),
                        _ => {}
                    }
                }
            }

            Ok(events)
        }
        Err(e) => {
            // A stream error after `Finished` is the benign close that
            // follows `[DONE]`; drop it. Before completion it's a real
            // transport failure (a dropped or stalled connection) that must
            // surface so the retry layer can act on it.
            if state.finished { Ok(vec![]) } else { Err(e) }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
