// qual:allow(srp, file_length=1200) reason: "provider, request building, stream mapping, and model catalog in one file; split in T-1hb8d4m"
use std::{collections::HashMap, future, sync::LazyLock, time::Duration};

use async_stream::stream;
use base64::Engine as _;
use chrono::NaiveDate;
use futures::{StreamExt as _, TryStreamExt as _};
use gemini_client_rs::{GeminiClient, GeminiError, types};
use indexmap::IndexMap;
use jp_attachment::AttachmentContent;
use jp_config::{
    assistant::tool_choice::ToolChoice,
    model::{
        id::{ModelIdConfig, Name, ProviderId},
        parameters::{ReasoningConfig, ReasoningEffort, ServiceTier},
    },
    providers::llm::google::GoogleConfig,
};
use jp_conversation::{
    ConversationStream,
    event::{ChatResponse, ConversationEvent, EventKind},
    thread::{ThreadParts, text_attachments_to_xml},
};
use jp_tool::ToolDefinition;
use serde_json::{Map, Value};
use tracing::{debug, trace, warn};

use super::{CONTINUE_MESSAGE, EventStream, Provider, lookup::find_listed, trace_to_tmpfile};
use crate::{
    StreamErrorKind,
    error::{
        Error, Result, StreamError, extract_retry_from_text, looks_like_context_window_error,
        looks_like_quota_error, parse_retry_delay,
    },
    event::{Event, EventMatcher, EventPatch, FinishReason, PatchAction},
    model::{
        ModelDeprecation, ModelDetails, ReasoningDetails, ReasoningMode,
        catalog::{Catalog, Entry},
    },
    query::ChatQuery,
    stream::with_response_keepalive,
};

static PROVIDER: ProviderId = ProviderId::Google;

/// How often to inject a synthetic keep-alive while a response is silent.
///
/// Stays below the enforced minimum `stream_idle_timeout_secs` (10s) so the
/// heartbeat always lands before the idle window elapses.
const RESPONSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

const THOUGHT_SIGNATURE_KEY: &str = "google_thought_signature";
const THOUGHT_SIGNATURE_DUMMY_VALUE: &str = "skip_thought_signature_validator";

#[derive(Debug, Clone)]
pub struct Google {
    client: GeminiClient,

    /// How long a response may stay silent before keep-alives stop, from
    /// `providers.llm.google.silence_allowance_secs`.
    ///
    /// `None` sends no keep-alives.
    silence_allowance: Option<Duration>,
}

impl Provider for Google {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails> {
        let id: ModelIdConfig = (PROVIDER, name.as_ref()).try_into()?;

        Ok(find_listed(&id, self.models())
            .await
            .unwrap_or_else(|| table_details(id)))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>> {
        Ok(self
            .client
            .list_models()
            .await?
            .into_iter()
            .map(map_model)
            .collect())
    }

    fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> impl Future<Output = Result<EventStream>> + Send {
        future::ready(self.open_stream(model, query))
    }
}

impl Google {
    /// Build the chat completion request and open its event stream.
    fn open_stream(&self, model: &ModelDetails, query: ChatQuery) -> Result<EventStream> {
        let client = self.client.clone();
        let (request, structured) = create_request(model, query)?;
        let slug = model.id.name.clone();

        debug!(stream = true, "Google chat completion stream request.");
        trace!(
            request = %trace_to_tmpfile("jp-google-request", &request),
            "Request payload."
        );

        let stream = call(client, request, slug, 0, structured);
        Ok(match self.silence_allowance {
            Some(allowance) => {
                with_response_keepalive(stream, RESPONSE_KEEPALIVE_INTERVAL, allowance)
            }
            None => stream,
        })
    }
}

fn call(
    client: GeminiClient,
    request: types::GenerateContentRequest,
    model: Name,
    tries: usize,
    is_structured: bool,
) -> EventStream {
    Box::pin(stream! {
        let mut state = IndexMap::new();
        let stream = client
            .stream_content(&model, &request)
            .await
            .map_err(StreamError::from)?
            .map_err(StreamError::from);

        // The client sends the request only once its stream is polled, so the
        // first chunk is the first sign that the server accepted it. A retry
        // after `UNEXPECTED_TOOL_CALL` re-enters this function, starting a new
        // response with its own `ResponseStart`.
        let mut started = false;

        tokio::pin!(stream);
        while let Some(event) = stream.next().await {
            if !started && event.is_ok() {
                started = true;
                yield Ok(Event::ResponseStart);
            }

            // Google rejects requests with stale thought signatures as a
            // 400 "Corrupted thought signature." Emit a patch to strip one from
            // the current turn and ask the caller to retry.
            if let Err(ref err) = event
                && is_corrupted_thought_signature(err)
            {
                if let Some(patches) = build_thought_signature_patch(&request) {
                    tracing::warn!(
                        "Corrupted thought signature, patching history and retrying: {err}"
                    );
                    yield Ok(Event::Patch(patches));
                    yield Ok(Event::Finished(FinishReason::Retry));
                    return;
                }

                // Nothing in the current turn can be stripped, so the error is
                // reported instead of answered with an ineffective retry.
                tracing::warn!(
                    "Corrupted thought signature, but the current turn carries none to strip: \
                     {err}"
                );
            }

            for event in map_response(event?, &mut state, is_structured).map_err(|e| StreamError::other(e.to_string()))? {
                // Sometimes the API returns an "unexpected tool call" error, if
                // a previous turn had tools available but those were made
                // unavailable in follow-up turns. This is a known issue:
                //
                // > Gemini models occasionally fail when invoking a tool,
                // > returning an UNEXPECTED_TOOL_CALL error. A temporary
                // > workaround is to retry the request.
                //
                // source: <https://developer.watson-orchestrate.ibm.com/release/knownissues>
                //
                // We already set the tool calling to `none` to prevent the
                // model from trying to call tools when none are available, but
                // this is to no avail, as we still observe the same behavior.
                //
                // So as a last resort, we do three retries to force the model
                // to generate a proper response, before giving up.
                let should_retry = matches!(&event, Event::Finished(FinishReason::Other(Value::String(s))) if s == "UNEXPECTED_TOOL_CALL");

                if should_retry && tries < 3 {
                    let mut next_stream = call(client.clone(), request.clone(), model.clone(), tries + 1, is_structured);
                    while let Some(item) = next_stream.next().await {
                        yield item;
                    }
                    return;
                }

                yield Ok(event);
            }
        }
    })
}

#[expect(clippy::too_many_lines)]
fn create_request(
    model: &ModelDetails,
    query: ChatQuery,
) -> Result<(types::GenerateContentRequest, bool)> {
    let ChatQuery {
        thread,
        tools,
        tool_choice,
        ..
    } = query;

    // Extract schema and config before into_parts() consumes the thread.
    let structured_schema = thread.events.schema();
    let is_structured = structured_schema.is_some();
    let config = thread.events.config()?;
    let parameters = &config.assistant.model.parameters;

    let service_tier = parameters.service_tier.and_then(convert_service_tier);

    let tools = convert_tools(tools);

    #[expect(clippy::cast_possible_wrap)]
    let max_output_tokens = parameters
        .max_tokens
        .or(model.max_output_tokens)
        .map(|v| v as i32);

    // We need to explicitly disallow any tool calls if there are no tools
    // available. This is because Gemini can "see" tool calls in its history and
    // try to call them again, even if they are not available.
    //
    // See also: <https://github.com/googleapis/python-genai/issues/1818>
    let tool_config = if tools.is_empty() {
        types::ToolConfig {
            function_calling_config: types::FunctionCallingConfig {
                mode: types::FunctionCallingMode::None,
                allowed_function_names: vec![],
            },
        }
    } else {
        convert_tool_choice(tool_choice)
    };

    let reasoning = model.custom_reasoning_config(
        parameters.reasoning,
        max_output_tokens.map(i32::cast_unsigned),
    );
    let supports_thinking = model.reasoning.is_some_and(|r| !r.is_unsupported());

    // Add thinking config if the model supports it.
    let thinking_config = if let Some(details) = model.reasoning.filter(|_| supports_thinking) {
        if let Some(config) = reasoning {
            // Reasoning is enabled — always include thoughts so they're
            // captured in the conversation. The display layer handles
            // visibility.
            Some(types::ThinkingConfig {
                include_thoughts: true,
                thinking_budget: if details.is_leveled() {
                    None
                } else {
                    // TODO: Once the `gemini` crate supports `-1` for "auto"
                    // thinking, use that here if `effort` is `Auto`.
                    //
                    // See: <https://ai.google.dev/gemini-api/docs/thinking#set-budget>
                    #[expect(clippy::cast_sign_loss)]
                    let tokens = config
                        .effort
                        .to_tokens(max_output_tokens.unwrap_or(32_000) as u32)
                        .min(details.max_tokens().unwrap_or(u32::MAX))
                        .max(details.min_tokens());
                    Some(tokens)
                },
                thinking_level: match details.mode() {
                    Some(ReasoningMode::Leveled {
                        xlow,
                        low,
                        medium,
                        high,
                        xhigh,
                        max: _,
                    }) => {
                        let level = config
                            .effort
                            .abs_to_rel(max_output_tokens.map(i32::cast_unsigned))
                            .unwrap_or(ReasoningEffort::Auto);

                        match level {
                            ReasoningEffort::None | ReasoningEffort::Xlow if xlow => {
                                Some(types::ThinkingLevel::Minimal)
                            }
                            ReasoningEffort::Low if low => Some(types::ThinkingLevel::Low),
                            ReasoningEffort::Medium if medium => Some(types::ThinkingLevel::Medium),
                            ReasoningEffort::High if high => Some(types::ThinkingLevel::High),
                            ReasoningEffort::XHigh if xhigh => Some(types::ThinkingLevel::XHigh),

                            // Any other level is unsupported and clamps to high
                            // (the documented default). Warn rather than clamp
                            // silently, so a setting that could not be honoured
                            // as asked is visible.
                            _ => {
                                warn!(
                                    id = %model.id,
                                    requested = ?level,
                                    "Model does not support the requested reasoning effort; \
                                     clamping to `high`."
                                );

                                Some(types::ThinkingLevel::High)
                            }
                        }
                    }
                    _ => None,
                },
            })
        } else if !details.can_disable() {
            // Reasoning is off, but this model rejects an explicit disable. Ask
            // for the least thinking it accepts and withhold the thoughts: a
            // leveled model takes its lowest level, a budgetted one its minimum
            // budget. Sending `thinking_budget: 0` here would both disable a
            // model that cannot be disabled and use the budget form for a
            // level-based one.
            Some(types::ThinkingConfig {
                include_thoughts: false,
                thinking_budget: (details.min_tokens() > 0).then(|| details.min_tokens()),
                thinking_level: details
                    .lowest_effort()
                    .and_then(|effort| effort_to_thinking_level(effort, max_output_tokens)),
            })
        } else if details.min_tokens() > 0 {
            // Model requires a minimum thinking budget — can't fully disable.
            Some(types::ThinkingConfig {
                include_thoughts: false,
                thinking_budget: Some(details.min_tokens()),
                thinking_level: None,
            })
        } else {
            // Reasoning is off — explicitly disable thinking.
            Some(types::ThinkingConfig {
                include_thoughts: false,
                thinking_budget: Some(0),
                thinking_level: None,
            })
        }
    } else if let (None, Some(config)) = (model.reasoning, reasoning) {
        // Reasoning support is unknown, meaning a model newer than this binary,
        // and the caller asked for reasoning.
        //
        // Request thoughts: sending no thinking config lets Gemini think while
        // withholding them, billing reasoning tokens that never reach the
        // transcript. Pass the effort through as a level rather than dropping
        // it, which would silently ignore the caller's setting. Every
        // budget-era model is in the table above, so a model that reaches here
        // postdates the level/budget split and takes levels.
        debug!(
            id = %model.id,
            inferred = true,
            "No reasoning capability reported; inferring leveled thinking."
        );

        Some(types::ThinkingConfig {
            include_thoughts: true,
            thinking_budget: None,
            thinking_level: effort_to_thinking_level(config.effort, max_output_tokens),
        })
    } else if model.reasoning.is_none()
        && matches!(parameters.reasoning, Some(ReasoningConfig::Off))
    {
        // Support is unknown and the caller explicitly turned reasoning off, so
        // send the documented disable and let the endpoint be the judge. Sending
        // nothing would take a provider default that, on modern models, thinks
        // and bills for reasoning the caller asked not to have. A rejected
        // disable is a visible error; silently billing is not.
        //
        // The endpoint matters here: a custom `base_url` may serve a model that
        // accepts a zero budget even where the canonical API would not.
        debug!(
            id = %model.id,
            inferred = true,
            "No reasoning capability reported; attempting the requested disable."
        );

        Some(types::ThinkingConfig {
            include_thoughts: false,
            thinking_budget: Some(0),
            thinking_level: None,
        })
    } else {
        None
    };

    let ThreadParts {
        system_parts,
        attachments,
        events,
    } = thread.into_parts();

    let parts: Vec<_> = system_parts
        .into_iter()
        .map(|text| types::ContentPart {
            data: types::ContentData::Text(text),
            thought: false,
            metadata: None,
            thought_signature: None,
        })
        .collect();

    // All attachments go in a user message before conversation events.
    // Google's system instruction only supports text.
    let mut attachment_parts = vec![];

    // Text attachments are serialized to XML to preserve source metadata.
    if let Some(xml) = text_attachments_to_xml(&attachments)? {
        attachment_parts.push(types::ContentPart {
            data: types::ContentData::Text(xml),
            thought: false,
            metadata: None,
            thought_signature: None,
        });
    }

    // Binary attachments as inline data, each preceded by a label.
    for attachment in &attachments {
        if let AttachmentContent::Binary { data, media_type } = &attachment.content {
            attachment_parts.push(types::ContentPart {
                data: types::ContentData::Text(format!("[Attached file: {}]", attachment.source)),
                thought: false,
                metadata: None,
                thought_signature: None,
            });
            attachment_parts.push(types::ContentPart::new_inline_data(
                media_type,
                &base64::engine::general_purpose::STANDARD.encode(data),
                false,
            ));
        }
    }

    let mut contents = vec![];
    if !attachment_parts.is_empty() {
        contents.push(types::Content {
            parts: attachment_parts,
            role: Some(types::Role::User),
        });
    }
    contents.extend(convert_events(events));

    // A retry or interrupt that committed partial output leaves the request
    // ending with a model turn, which Gemini rejects with "Requests ending with
    // a model turn are not supported." Unless the model is known to continue
    // from it, end with a user turn asking it to pick up where it stopped.
    if contents
        .last()
        .is_some_and(|c| c.role == Some(types::Role::Model))
        && !model.supports_prefill()
    {
        debug!("Appending synthetic continue message (model does not support prefill).");
        contents.push(types::Content {
            parts: vec![types::ContentPart {
                data: types::ContentData::Text(CONTINUE_MESSAGE.to_owned()),
                thought: false,
                metadata: None,
                thought_signature: None,
            }],
            role: Some(types::Role::User),
        });
    }

    // Set structured output config on GenerationConfig when a schema is present.
    // We use `_responseJsonSchema` (the JSON Schema field) rather than
    // `responseSchema` (the OpenAPI Schema field) so that standard JSON
    // Schema properties like `additionalProperties` are accepted.
    //
    // The schema is transformed to rewrite unsupported properties (e.g.
    // `const` → `enum`) so constraints aren't silently dropped.
    let (response_mime_type, response_json_schema) = match structured_schema {
        Some(schema) => (
            Some("application/json".to_owned()),
            Some(Value::Object(transform_schema(schema))),
        ),
        None => (None, None),
    };

    Ok((
        types::GenerateContentRequest {
            system_instruction: if parts.is_empty() {
                None
            } else {
                Some(types::Content { parts, role: None })
            },
            contents,
            tools,
            tool_config: Some(tool_config),
            generation_config: Some(types::GenerationConfig {
                max_output_tokens,
                #[expect(clippy::cast_lossless)]
                temperature: parameters.temperature.map(|v| v as f64),
                #[expect(clippy::cast_lossless)]
                top_p: parameters.top_p.map(|v| v as f64),
                #[expect(clippy::cast_possible_wrap)]
                top_k: parameters.top_k.map(|v| v as i32),
                thinking_config,
                response_mime_type,
                response_json_schema,
                ..Default::default()
            }),
            service_tier,
        },
        is_structured,
    ))
}

/// Map a Gemini model to a `ModelDetails`.
///
/// Limits and the display name come from the API.
/// The rest comes from [`MODEL_OVERRIDES`] when the model is listed there, and
/// is unknown otherwise.
fn map_model(model: types::Model) -> ModelDetails {
    let name = model.base_model_id.as_str();
    let Ok(id) = ModelIdConfig::try_from((PROVIDER, name)) else {
        return ModelDetails::empty((PROVIDER, "unknown").try_into().unwrap());
    };

    let mut details = model_overrides(name).cloned().unwrap_or_else(|| {
        trace!(
            name,
            display_name = model.display_name,
            "Missing model details. Falling back to generic model details."
        );

        ModelDetails::empty(id.clone())
    });

    // Reported under the id the API named, which may be an alias.
    details.id = id;
    details.display_name = Some(model.display_name);
    details.context_window = Some(model.input_token_limit);
    details.max_output_tokens = Some(model.output_token_limit);

    // The API reports whether the model can think at all, but not its effort
    // levels, so any ladder still comes from the catalog.
    details.reasoning = apply_thinking_support(details.reasoning, model.thinking);

    details
}

/// Build [`ModelDetails`] for `id` from [`MODEL_OVERRIDES`] alone.
///
/// Returns [`ModelDetails::empty`] if `id` is not in the table.
fn table_details(id: ModelIdConfig) -> ModelDetails {
    let mut details = model_overrides(&id.name)
        .cloned()
        .unwrap_or_else(|| ModelDetails::empty(id.clone()));

    // Preserve the requested ID when `id.name` matched an alias entry in
    // `MODEL_OVERRIDES`.
    details.id = id;
    details
}

/// Look up the details for `id`, under its canonical id or an alias.
///
/// `None` for a model absent from [`MODEL_OVERRIDES`].
fn model_overrides(id: &str) -> Option<&'static ModelDetails> {
    MODEL_OVERRIDES.get(id)
}

/// The Gemini facts the API does not report: the reasoning ladder, knowledge
/// cutoff, deprecation, and structured output support.
///
/// Display names and token limits are left unset here; `map_model` takes them
/// from the API.
///
/// Note that `/v1beta/models` lists models that `generateContent` no longer
/// serves, so being listed is not evidence a model is callable.
/// A documented shutdown date is the *earliest* a model might be retired rather
/// than the date it was, so a date in the past does not mean the id is gone.
/// Ids confirmed to return 404 are removed; the rest keep their documented
/// date.
///
/// See: <https://ai.google.dev/gemini-api/docs/models> See:
/// <https://ai.google.dev/gemini-api/docs/deprecations> See:
/// <https://ai.google.dev/gemini-api/docs/thinking#levels-budgets>
static MODEL_OVERRIDES: LazyLock<Catalog<ModelDetails>> = LazyLock::new(|| {
    let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
    let id = |name: &str| ModelIdConfig::try_from((PROVIDER, name)).unwrap();

    Catalog::new(vec![
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-carbon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-argon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-hydrogen"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, true, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-4-neon"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, true, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[
                "gemini-3.1-pro-preview",
                "gemini-3.1-pro-preview-customtools",
            ],
            value: ModelDetails {
                id: id("gemini-pro-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &["gemini-3-flash-preview"],
            value: ModelDetails {
                id: id("gemini-flash-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(true, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-3.8-flash"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(
                    ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
                ),
                knowledge_cutoff: Some(date(2026, 3, 1)),
                deprecated: Some(ModelDeprecation::Active),
                structured_output: Some(true),
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        // Closed to new users rather than retired: `generateContent` answers 404
        // "no longer available to new users" for a key that never had access,
        // while existing users are served until the announced shutdown. Note that
        // a bare 404 cannot distinguish this from a retired model; only the error
        // body can.
        //
        // The entry earns its place because this is a budget-era model. Without
        // it the catch-all infers a thinking *level*, which this generation does
        // not accept.
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-2.5-flash"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(0, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.6-flash",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &["gemini-2.5-flash-lite"],
            value: ModelDetails {
                id: id("gemini-flash-lite-latest"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(512, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.1-flash-lite",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
        Entry {
            aliases: &[],
            value: ModelDetails {
                id: id("gemini-2.5-pro"),
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                reasoning: Some(ReasoningDetails::budgetted(512, Some(24576))),
                knowledge_cutoff: Some(date(2025, 1, 1)),
                deprecated: Some(ModelDeprecation::deprecated(
                    &"recommended replacement: gemini-3.1-pro-preview",
                    Some(date(2026, 10, 16)),
                )),
                structured_output: None,
                prefill: None,
                subscription: None,
                features: vec![],
            },
        },
    ])
});

/// Map a reasoning effort onto the nearest thinking level, without consulting a
/// ladder.
///
/// Returns `None` for `Auto`, leaving the choice to the model.
/// Callers that know the model's ladder should resolve against it first; this
/// is the fallback for an effort that has to be expressed as a level
/// regardless.
fn effort_to_thinking_level(
    effort: ReasoningEffort,
    max_output_tokens: Option<i32>,
) -> Option<types::ThinkingLevel> {
    let effort = effort
        .abs_to_rel(max_output_tokens.map(i32::cast_unsigned))
        .unwrap_or(ReasoningEffort::Auto);

    match effort {
        ReasoningEffort::Auto => None,
        ReasoningEffort::None | ReasoningEffort::Xlow => Some(types::ThinkingLevel::Minimal),
        ReasoningEffort::Low => Some(types::ThinkingLevel::Low),
        ReasoningEffort::Medium => Some(types::ThinkingLevel::Medium),
        // `abs_to_rel` has already converted any absolute budget.
        ReasoningEffort::High | ReasoningEffort::Absolute(_) => Some(types::ThinkingLevel::High),
        ReasoningEffort::XHigh | ReasoningEffort::Max => Some(types::ThinkingLevel::XHigh),
    }
}

/// Reconcile the table's reasoning entry with the API's answer on whether the
/// model thinks at all.
///
/// The API is authoritative here: sending a thinking budget to a model that
/// does not think configures a mode it does not have.
/// It does not report effort levels though, so a thinking model with no table
/// entry stays `None`, leaving the ladder unknown so the request still asks for
/// its thoughts.
fn apply_thinking_support(
    reasoning: Option<ReasoningDetails>,
    thinks: bool,
) -> Option<ReasoningDetails> {
    if thinks {
        reasoning
    } else {
        Some(ReasoningDetails::unsupported())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentMode {
    Reasoning,
    Message,
    FunctionCall,
}

impl ContentMode {
    fn is_reasoning(self) -> bool {
        matches!(self, Self::Reasoning)
    }
}

struct CandidateState {
    current_virtual_index: usize,
    last_mode: Option<ContentMode>,

    /// Whether the message at the current index holds non-whitespace text.
    /// A message without it is never committed.
    has_visible_text: bool,
}

impl CandidateState {
    fn new(base_index: usize) -> Self {
        Self {
            current_virtual_index: base_index * 1000,
            last_mode: None,
            has_visible_text: false,
        }
    }

    /// Events carrying a thought signature that arrived on a part with no text.
    ///
    /// Google requires a signature to go back inside the part it arrived on.
    /// Streaming splits one part into chunks, so the signature joins the open
    /// content only when the empty part is the same kind: a thought part joins
    /// the open reasoning, and a non-thought part joins the open message when
    /// that message will be committed.
    /// Otherwise the part becomes an empty reasoning item of its own, since
    /// reasoning is committed whatever its content; the next request sends it
    /// back as a non-thought part.
    fn signature_events(
        &mut self,
        signature: String,
        thought: bool,
        is_structured: bool,
    ) -> Vec<Event> {
        let index = self.current_virtual_index;
        let joined = match self.last_mode {
            Some(ContentMode::Reasoning) if thought => Some(Event::reasoning(index, "")),
            Some(ContentMode::Message) if !thought && self.has_visible_text && is_structured => {
                Some(Event::structured(index, ""))
            }
            Some(ContentMode::Message) if !thought && self.has_visible_text => {
                Some(Event::message(index, ""))
            }
            _ => None,
        };
        if let Some(event) = joined {
            return vec![event.with_metadata_field(THOUGHT_SIGNATURE_KEY, signature)];
        }

        let mut events = vec![];
        if self.last_mode.is_some() {
            events.push(Event::flush(index));
            self.current_virtual_index += 1;
        }
        self.last_mode = Some(ContentMode::Reasoning);
        self.has_visible_text = false;
        events.push(
            Event::reasoning(self.current_virtual_index, "")
                .with_metadata_field(THOUGHT_SIGNATURE_KEY, signature),
        );
        events
    }
}

fn map_response(
    response: types::GenerateContentResponse,
    state: &mut IndexMap<usize, CandidateState>,
    is_structured: bool,
) -> Result<Vec<Event>> {
    debug!("Received response from Google API.");
    trace!(
        response = serde_json::to_string(&response).unwrap_or_default(),
        "Response payload."
    );

    response
        .candidates
        .into_iter()
        .flat_map(|v| map_candidate(v, state, is_structured))
        .try_fold(vec![], |mut acc, events| {
            acc.extend(events);
            Ok(acc)
        })
}

fn map_candidate(
    candidate: types::Candidate,
    states: &mut IndexMap<usize, CandidateState>,
    is_structured: bool,
) -> Result<Vec<Event>> {
    let types::Candidate {
        content,
        finish_reason,
        index,
        ..
    } = candidate;

    let mut events = Vec::new();
    let index = index.unwrap_or_default() as usize;
    let state = states
        .entry(index)
        .or_insert_with(|| CandidateState::new(index));

    for part in content.into_iter().flat_map(|v| v.parts) {
        let types::ContentPart {
            thought,
            data,
            thought_signature,
            ..
        } = part;

        // Google sometimes sends empty text parts (e.g. the final chunk of a
        // thinking+tool_use response with finishReason: STOP). Skip them before
        // mode transition logic to avoid spurious flushes. The part can still
        // carry the response's thought signature, which the next request needs.
        if matches!(&data, types::ContentData::Text(text) if text.is_empty()) {
            if let Some(signature) = thought_signature {
                events.extend(state.signature_events(signature, thought, is_structured));
            }
            continue;
        }

        // Determine what "mode" the content is in.
        let mode = if matches!(data, types::ContentData::FunctionCall(_)) {
            ContentMode::FunctionCall
        } else if thought {
            ContentMode::Reasoning
        } else {
            ContentMode::Message
        };

        // If we change from one mode to another, flush the current index, and
        // increment the current (virtual) index by one.
        //
        // We also increment the virtual index if we're in a function call, as
        // function calls are always standalone events.
        if state
            .last_mode
            .is_some_and(|v| v != mode || v == ContentMode::FunctionCall)
        {
            events.push(Event::flush(state.current_virtual_index));

            state.current_virtual_index += 1;
            state.has_visible_text = false;
        }

        // Store the current mode for the next iteration.
        state.last_mode = Some(mode);
        if mode == ContentMode::Message
            && matches!(&data, types::ContentData::Text(text) if !text.trim().is_empty())
        {
            state.has_visible_text = true;
        }

        let index = state.current_virtual_index;
        let mut event = match data {
            types::ContentData::Text(text) if mode.is_reasoning() => Event::reasoning(index, text),
            types::ContentData::Text(text) if is_structured => Event::structured(index, text),
            types::ContentData::Text(text) => Event::message(index, text),
            types::ContentData::FunctionCall(types::FunctionCall {
                id,
                name,
                arguments,
            }) => {
                let tool_id = id.unwrap_or_else(|| format!("{name}_{index}"));
                let args_json = match arguments {
                    // The Gemini client deserializes a function call without `args` as `Value::Null`.
                    Value::Null => "{}".to_owned(),
                    Value::Object(map) => serde_json::to_string(&map).unwrap_or_default(),
                    v => serde_json::to_string(&v).unwrap_or_default(),
                };

                // Google sends tool calls as a single block. Attach the thought
                // signature (if present) to the start event so it propagates
                // through `EventBuilder` into the persisted
                // `ConversationEvent`.
                let mut start = Event::tool_call_start(index, tool_id, name);
                if let Some(v) = thought_signature {
                    start.add_metadata_field(THOUGHT_SIGNATURE_KEY, v);
                }
                events.push(start);
                events.push(Event::tool_call_args(index, args_json));

                continue;
            }
            _ => continue,
        };

        if let Some(v) = thought_signature {
            event.add_metadata_field(THOUGHT_SIGNATURE_KEY, v);
        }

        events.push(event);
    }

    if let Some(reason) = finish_reason {
        // For `MaxTokens`, we do not flush any indices, as we assume the active
        // indices aren't complete yet. The caller can still decide to flush
        // manually.
        if matches!(reason, types::FinishReason::MaxTokens) {
            events.push(Event::Finished(FinishReason::MaxTokens));
            return Ok(events);
        }

        events.extend(
            states
                .values()
                .map(|s| Event::flush(s.current_virtual_index)),
        );

        match reason {
            types::FinishReason::Stop => {
                events.push(Event::Finished(FinishReason::Completed));
            }
            v => {
                events.push(Event::Finished(FinishReason::Other(serde_json::to_value(
                    &v,
                )?)));
            }
        }
    }

    Ok(events)
}

impl TryFrom<&GoogleConfig> for Google {
    type Error = Error;

    fn try_from(config: &GoogleConfig) -> Result<Self> {
        let (api_key, _) =
            super::api_key_chain::resolve("google", &config.auth, &config.api_key_env)?;

        Ok(Google {
            client: GeminiClient::new(api_key).with_api_url(config.base_url.clone()),
            silence_allowance: match config.silence_allowance_secs {
                0 => None,
                secs => Some(Duration::from_secs(u64::from(secs))),
            },
        })
    }
}

/// Map a requested tier onto Gemini's `service_tier` field.
fn convert_service_tier(tier: ServiceTier) -> Option<types::ServiceTier> {
    match tier {
        ServiceTier::Off => None,
        ServiceTier::Flex => Some(types::ServiceTier::Flex),
        ServiceTier::Standard => Some(types::ServiceTier::Standard),
        ServiceTier::Priority => Some(types::ServiceTier::Priority),
    }
}

/// Transform a JSON schema to conform to Google's structured output
/// constraints.
///
/// Google's Gemini API supports a subset of JSON Schema.
/// This transformation:
///
/// - Inlines `$ref` references by replacing them with the referenced `$defs`
/// - Removes `$defs`/`definitions` from the output after inlining
/// - Rewrites `const` to `enum` with a single value (Google ignores `const`)
/// - Adds `propertyOrdering` to objects with multiple properties
/// - Recursively processes `anyOf`, object properties, `additionalProperties`,
///   array `items`, and `prefixItems`
///
/// Mirrors the logic from Google's Python SDK `process_schema`.
///
/// See: <https://ai.google.dev/gemini-api/docs/structured-output>
fn transform_schema(mut src: Map<String, Value>) -> Map<String, Value> {
    // Extract $defs from the root. They are inlined wherever $ref appears
    // and discarded from the output.
    let defs = src
        .remove("$defs")
        .or_else(|| src.remove("definitions"))
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();

    process_schema(src, &defs)
}

/// Core recursive processor for a single schema node.
fn process_schema(mut src: Map<String, Value>, defs: &Map<String, Value>) -> Map<String, Value> {
    // Resolve $ref by inlining the referenced definition.
    if let Some(Value::String(ref_path)) = src.remove("$ref")
        && let Some(resolved) = resolve_ref(&ref_path, defs)
    {
        let mut merged = resolved;
        // Preserve sibling fields (e.g. description, nullable) from the
        // referring schema — the definition's own fields take precedence.
        for (k, v) in src {
            merged.entry(k).or_insert(v);
        }
        return process_schema(merged, defs);
    }

    // Rewrite `const` to `enum` with a single-element array. Google supports
    // `enum` for strings and numbers but not `const`.
    if let Some(val) = src.remove("const") {
        src.insert("enum".into(), Value::Array(vec![val]));
    }

    // Handle anyOf: recurse into each variant, then return early (matching the
    // Python SDK's behavior).
    if let Some(Value::Array(variants)) = src.remove("anyOf") {
        src.insert(
            "anyOf".into(),
            Value::Array(
                variants
                    .into_iter()
                    .map(|v| resolve_and_process(v, defs))
                    .collect(),
            ),
        );
        return src;
    }

    // Type-specific processing.
    match src.get("type").and_then(Value::as_str) {
        Some("object") => {
            if let Some(Value::Object(props)) = src.remove("properties") {
                let keys: Vec<String> = props.keys().cloned().collect();
                let processed: Map<String, Value> = props
                    .into_iter()
                    .map(|(k, v)| (k, resolve_and_process(v, defs)))
                    .collect();

                // Deterministic output ordering for objects with >1 property.
                if keys.len() > 1 && !src.contains_key("propertyOrdering") {
                    src.insert(
                        "propertyOrdering".into(),
                        Value::Array(keys.into_iter().map(Value::String).collect()),
                    );
                }

                src.insert("properties".into(), Value::Object(processed));
            }

            // Process additionalProperties when it's a schema (not a boolean).
            if let Some(additional) = src.remove("additionalProperties") {
                src.insert("additionalProperties".into(), match additional {
                    Value::Object(schema) => Value::Object(process_schema(schema, defs)),
                    other => other,
                });
            }
        }
        Some("array") => {
            if let Some(items) = src.remove("items") {
                src.insert("items".into(), resolve_and_process(items, defs));
            }

            if let Some(Value::Array(prefixes)) = src.remove("prefixItems") {
                src.insert(
                    "prefixItems".into(),
                    Value::Array(
                        prefixes
                            .into_iter()
                            .map(|v| resolve_and_process(v, defs))
                            .collect(),
                    ),
                );
            }
        }
        _ => {}
    }

    src
}

/// Resolve any `$ref` inside a value, then recursively process it.
fn resolve_and_process(value: Value, defs: &Map<String, Value>) -> Value {
    match value {
        Value::Object(map) => Value::Object(process_schema(map, defs)),
        other => other,
    }
}

/// Look up a `$ref` path (e.g. `#/$defs/MyType`) in the definitions map.
fn resolve_ref(ref_path: &str, defs: &Map<String, Value>) -> Option<Map<String, Value>> {
    let name = ref_path.rsplit("defs/").next().unwrap_or(ref_path);
    defs.get(name).and_then(Value::as_object).cloned()
}

fn convert_tool_choice(choice: ToolChoice) -> types::ToolConfig {
    let (mode, allowed_function_names) = match choice {
        ToolChoice::None => (types::FunctionCallingMode::None, vec![]),
        ToolChoice::Auto => (types::FunctionCallingMode::Validated, vec![]),
        ToolChoice::Required => (types::FunctionCallingMode::Any, vec![]),
        ToolChoice::Function(name) => (types::FunctionCallingMode::Any, vec![name]),
    };

    types::ToolConfig {
        function_calling_config: types::FunctionCallingConfig {
            mode,
            allowed_function_names,
        },
    }
}

/// Close the root object of a tool's parameters schema.
///
/// Gemini accepts JSON Schema as declared, references included, so the document
/// passes through.
/// Only `additionalProperties` is added, to state that the argument object
/// takes no keys beyond the ones it declares.
fn closed_object_schema(parameters: Value) -> Value {
    let mut document = match parameters {
        Value::Object(document) => document,
        other => return other,
    };

    document
        .entry("additionalProperties")
        .or_insert(Value::Bool(false));

    Value::Object(document)
}

fn convert_tools(tools: Vec<ToolDefinition>) -> Vec<types::Tool> {
    tools
        .into_iter()
        .map(|tool| {
            types::Tool::FunctionDeclaration(types::ToolConfigFunctionDeclaration {
                function_declarations: vec![types::FunctionDeclaration {
                    parameters: None,
                    parameters_json_schema: Some(closed_object_schema(tool.parameters)),
                    name: tool.name,
                    description: tool
                        .docs
                        .schema_description()
                        .unwrap_or_default()
                        .to_owned(),
                    response: None,
                }],
            })
        })
        .collect()
}

/// Assign a dummy thought signature to the first function call of each model
/// step if it has none, so Gemini skips signature validation.
///
/// Gemini models that enforce thought signatures reject a request in which the
/// first function call of any step in the current turn lacks one, such as a
/// call from another model's history or one with a stripped signature.
/// Earlier turns are not validated, but signing every step keeps this
/// independent of where the current turn starts.
///
/// Gemini signs only the first of a step's parallel function calls, so
/// subsequent calls stay unsigned.
///
/// See: <https://ai.google.dev/gemini-api/docs/thought-signatures>
fn sign_first_function_calls(contents: &mut [types::Content]) {
    for content in contents
        .iter_mut()
        .filter(|c| c.role == Some(types::Role::Model))
    {
        let first_call = content
            .parts
            .iter_mut()
            .find(|p| matches!(p.data, types::ContentData::FunctionCall(_)));

        if let Some(part) = first_call
            && part.thought_signature.is_none()
        {
            part.thought_signature = Some(THOUGHT_SIGNATURE_DUMMY_VALUE.to_owned());
        }
    }
}

fn convert_events(events: ConversationStream) -> Vec<types::Content> {
    // Google requires the `ToolCallResponse` to contain the name of the tool
    // call from the `ToolCallRequest`, even though they also share the same ID.
    //
    // We don't store tool call names in `ToolCallResponse`, so we have to track
    // that here by storing the names of `ToolCallRequest`s, keyed by IDs, and
    // then using them for `ToolCallResponse`s with the same ID.
    //
    // This assumes that the invariant holds that a request always precedes its
    // response, but if that is untrue, we silently proceed without erroring.
    let mut tool_call_names = HashMap::new();

    let mut contents: Vec<types::Content> = events
        .into_iter()
        .filter_map(|event| {
            let ConversationEvent {
                kind, mut metadata, ..
            } = event.event;

            let (role, mut part) = match kind {
                EventKind::ChatRequest(request) => (
                    types::Role::User,
                    types::ContentData::Text(request.content).into(),
                ),
                EventKind::ChatResponse(response) => {
                    let is_reasoning = response.is_reasoning();
                    let text = match response {
                        ChatResponse::Message { message } => message,
                        ChatResponse::Reasoning { reasoning } => reasoning,
                        ChatResponse::Structured { data } => data.to_string(),
                    };
                    // Reasoning with no text exists only to carry a signature
                    // Google sent on a non-thought part with no text. Resend it
                    // as that part.
                    let thought = is_reasoning
                        && !(text.is_empty() && metadata.contains_key(THOUGHT_SIGNATURE_KEY));
                    (types::Role::Model, types::ContentPart {
                        thought,
                        data: types::ContentData::Text(text),
                        metadata: None,
                        thought_signature: None,
                    })
                }
                EventKind::ToolCallRequest(request) => (types::Role::Model, types::ContentPart {
                    data: types::ContentData::FunctionCall(types::FunctionCall {
                        name: {
                            tool_call_names.insert(request.id.clone(), request.name.clone());
                            request.name
                        },
                        id: Some(request.id),
                        arguments: Value::Object(request.arguments),
                    }),

                    thought_signature: None,
                    thought: false,
                    metadata: None,
                }),
                EventKind::ToolCallResponse(response) => (
                    types::Role::User,
                    types::ContentData::FunctionResponse(types::FunctionResponse {
                        name: tool_call_names.remove(&response.id).unwrap_or_default(),
                        id: Some(response.id),
                        response: types::FunctionResponsePayload {
                            content: match response.result {
                                Ok(content) => Value::String(content),
                                Err(error) => Value::String(error),
                            },
                        },
                    })
                    .into(),
                ),
                _ => return None,
            };

            if part.thought_signature.is_none() {
                part.thought_signature = metadata
                    .shift_remove(THOUGHT_SIGNATURE_KEY)
                    .and_then(|v| v.as_str().map(str::to_owned));
            }

            Some((role, part))
        })
        .fold(vec![], |mut messages, (role, part)| {
            match messages.last_mut() {
                // If the last message has the same role, append part to it
                Some(last) if last.role == Some(role) => last.parts.push(part),
                // Different role or no messages yet, start a new message
                _ => messages.push(types::Content {
                    role: Some(role),
                    parts: vec![part],
                }),
            }

            messages
        });

    sign_first_function_calls(&mut contents);
    contents
}

/// The `google.rpc.Status` details of a failed API call, empty if the response
/// carried none.
///
/// `GeminiError::Api` wraps every failed response as `{"status": <http status>,
/// "message": <body>, "context": …}`, so Google's error payload sits under
/// `/message/error`.
fn error_details(value: &Value) -> &[Value] {
    value
        .pointer("/message/error/details")
        .and_then(Value::as_array)
        .map_or_default(Vec::as_slice)
}

/// The delay Gemini asks the caller to wait, read from the
/// `google.rpc.RetryInfo` entry of an error's details.
///
/// Gemini answers 429 without a `Retry-After` header, so the details array is
/// the only place the delay is reported.
fn retry_info_delay(details: &[Value]) -> Option<Duration> {
    details
        .iter()
        .filter_map(|detail| detail.get("retryDelay").and_then(Value::as_str))
        .find_map(parse_retry_delay)
}

/// Whether the violated quota in a `google.rpc.QuotaFailure` entry is a daily
/// allowance.
///
/// Gemini reports both a per-minute rate limit and an exhausted daily allowance
/// as a 429 `RESOURCE_EXHAUSTED`.
/// The violated `quotaId` is what separates them:
/// `GenerateRequestsPerDayPerProjectPerModel-FreeTier` against
/// `GenerateRequestsPerMinutePerProjectPerModel-FreeTier`.
fn violates_daily_quota(details: &[Value]) -> bool {
    details
        .iter()
        .filter_map(|detail| detail.get("violations").and_then(Value::as_array))
        .flatten()
        .filter_map(|violation| violation.get("quotaId").and_then(Value::as_str))
        .any(|quota_id| quota_id.to_ascii_lowercase().contains("perday"))
}

/// Build the fatal error for an API quota that no retry can clear.
fn insufficient_quota(msg: &str, source: GeminiError) -> StreamError {
    StreamError::new(
        StreamErrorKind::InsufficientQuota,
        format!(
            "Insufficient API quota. Check your plan and billing details at \
             https://console.cloud.google.com/billing. ({msg})"
        ),
    )
    .with_source(source)
}

impl From<GeminiError> for StreamError {
    fn from(err: GeminiError) -> Self {
        match err {
            GeminiError::Http(error) => Self::from(error),
            GeminiError::EventSource(reqwest_eventsource::Error::Transport(error)) => {
                Self::from(error)
            }
            GeminiError::EventSource(reqwest_eventsource::Error::StreamEnded) => {
                StreamError::transient("stream ended unexpectedly")
            }
            GeminiError::EventSource(error) => {
                StreamError::other(error.to_string()).with_source(error)
            }
            GeminiError::Api(ref value) => {
                let msg = err.to_string();
                let status = value.get("status").and_then(Value::as_u64);
                let details = error_details(value);
                let retry_after =
                    retry_info_delay(details).or_else(|| extract_retry_from_text(&msg));

                if status == Some(429) {
                    // An exhausted daily allowance arrives as a rate limit, but no
                    // amount of backoff clears it, and the accompanying retry delay
                    // is not the time until the allowance resets.
                    if violates_daily_quota(details) {
                        return insufficient_quota(&msg, err);
                    }

                    return StreamError::rate_limit(retry_after).with_source(err);
                }

                // A 5xx is the server failing to serve a request it accepted, so
                // the same request can succeed on the next attempt. Flex-tier
                // traffic is shed this way when capacity is constrained.
                if matches!(status, Some(500 | 502 | 503 | 504)) {
                    let error = StreamError::transient(msg).with_source(err);
                    return match retry_after {
                        Some(duration) => error.with_retry_after(duration),
                        None => error,
                    };
                }

                if looks_like_quota_error(&msg) {
                    return insufficient_quota(&msg, err);
                }

                if unknown_model_name(value).is_some() {
                    return StreamError::unknown_model(msg).with_source(err);
                }

                // An oversized prompt is the same size on the next attempt, so it
                // is fatal rather than retryable.
                if looks_like_context_window_error(&msg) {
                    return StreamError::context_window_exceeded(msg).with_source(err);
                }

                StreamError::other(msg).with_source(err)
            }
            GeminiError::Json { data, error } => StreamError::other(data).with_source(error),
            GeminiError::FunctionExecution(msg) => StreamError::other(msg),
        }
    }
}

impl From<GeminiError> for Error {
    fn from(error: GeminiError) -> Self {
        if let GeminiError::Api(api) = &error
            && let Some(model) = unknown_model_name(api)
        {
            return Self::UnknownModel(model.to_owned());
        }

        Self::Gemini(error)
    }
}

/// Extract the rejected model name from a Gemini `404` unknown-model error.
///
/// Gemini reports unknown models with a `404` status and a message naming the
/// model resource: `models/<name> is not found for API version ...`.
/// A `404` for a wrong endpoint carries no such message.
fn unknown_model_name(api: &Value) -> Option<&str> {
    if api.get("status").and_then(Value::as_u64) != Some(404) {
        return None;
    }

    let message = api.pointer("/message/error/message")?.as_str()?;
    let name = message.strip_prefix("models/")?.split(' ').next()?;

    (!name.is_empty()).then_some(name)
}

/// Returns `true` if the error is a Google API 400 "Corrupted thought
/// signature." rejection.
fn is_corrupted_thought_signature(err: &StreamError) -> bool {
    err.kind == StreamErrorKind::Other && err.message().contains("Corrupted thought signature")
}

/// Build a patch to remove one `google_thought_signature` from the current
/// turn.
///
/// Google validates thought signatures only within the current turn, so a
/// signature from an earlier turn is never the one it rejected; stripping one
/// would degrade the conversation without changing the outcome.
/// The search is therefore scoped to the current turn, and the error is
/// reported unchanged when that turn holds no strippable signature.
///
/// Google's error doesn't say which signature is bad, so within the turn they
/// are degraded one per round.
/// A turn holds a handful of steps, which bounds the walk.
///
/// See
/// <https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/thought-signatures>.
fn build_thought_signature_patch(
    request: &types::GenerateContentRequest,
) -> Option<Vec<EventPatch>> {
    let sig = request
        .contents
        .get(current_turn_start(&request.contents)..)?
        .iter()
        .flat_map(|content| &content.parts)
        .filter_map(|part| part.thought_signature.as_ref())
        .find(|sig| sig.as_str() != THOUGHT_SIGNATURE_DUMMY_VALUE)?;

    Some(vec![EventPatch {
        matcher: EventMatcher::MetadataValue {
            key: THOUGHT_SIGNATURE_KEY.to_owned(),
            value: sig.clone(),
        },
        action: PatchAction::RemoveMetadata(THOUGHT_SIGNATURE_KEY.to_owned()),
    }])
}

/// Index of the content that begins the current turn.
///
/// Google defines a turn as beginning at the most recent user message that is
/// not a function response, so a tool-use loop of any length is one turn: its
/// function responses are user messages but do not start a new one.
///
/// Returns `0` when no such message exists.
fn current_turn_start(contents: &[types::Content]) -> usize {
    contents
        .iter()
        .rposition(|content| {
            matches!(content.role, Some(types::Role::User))
                && !is_function_response_content(content)
        })
        .unwrap_or(0)
}

/// Returns `true` if every part of the content is a function response.
fn is_function_response_content(content: &types::Content) -> bool {
    !content.parts.is_empty()
        && content
            .parts
            .iter()
            .all(|part| matches!(part.data, types::ContentData::FunctionResponse(_)))
}

#[cfg(test)]
pub(super) mod tests;
