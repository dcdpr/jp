//! Conversation title generation.
//!
//! [`generate`] is the entry point: it shapes a conversation into a structured
//! output request and returns the candidate titles the model produced.
//! [`resolve_model`] picks the model that request runs on.
//!
//! The schema and instruction helpers are public so callers can measure or
//! inspect the request they are about to make.

use std::sync::Arc;

use jp_config::{
    AppConfig,
    assistant::{
        instructions::InstructionsConfig, sections::SectionConfig, tool_choice::ToolChoice,
    },
    model::{
        ModelConfig,
        id::OptionalModelIdConfig,
        parameters::{CustomReasoningConfig, ParametersConfig, ReasoningEffort},
    },
};
use jp_conversation::{ConversationStream, event::ChatRequest, thread::ThreadBuilder};
use serde_json::{Map, Value, json};

use crate::{
    DynProvider,
    error::Result,
    event::NoticeSink,
    event_builder,
    model::ModelDetails,
    query::{ChatQuery, Truncation},
    retry::{RetryConfig, collect_with_retry},
    window,
};

/// A request for LLM-generated conversation titles.
#[derive(Debug)]
pub struct TitleRequest {
    /// The conversation to generate titles for.
    ///
    /// Taken by value: the request appends its own turn and may drop older
    /// events to fit the model's context window, so callers pass a clone of the
    /// stream they want to keep.
    pub events: ConversationStream,

    /// The model the request runs on, with the parameters it runs under.
    ///
    /// These parameters are the only ones the request carries: reasoning
    /// effort, max tokens, temperature and provider-specific values are taken
    /// from here and never inherited from the conversation.
    /// See [`resolve_model`].
    pub model: ModelConfig,

    /// How many candidate titles to ask for.
    pub count: usize,

    /// Titles the user already rejected, which the model must avoid.
    pub rejected: Vec<String>,

    /// Output byte ceiling for the request, from
    /// `assistant.request.max_response_bytes`.
    /// A runaway response is cut off past this and surfaced as a non-retryable
    /// error rather than regenerated.
    /// `None` leaves the response unbounded.
    pub max_response_bytes: Option<u64>,

    /// Where the provider's notices go, such as a switch to another credential.
    pub notices: NoticeSink,
}

/// Resolve the model that conversation-title generation runs on.
///
/// `override_id` wins when set; otherwise `conversation.title.generate.model`
/// is used, falling back to the assistant model's ID.
/// Parameters come from `conversation.title.generate.model` when it is
/// configured and start fresh otherwise, so a title request never inherits the
/// conversation's own parameters.
///
/// Reasoning defaults to low effort with the trace excluded: a title is a short
/// factual summary, and deep reasoning on every new conversation rarely earns
/// its cost.
/// An explicit reasoning setting on the title model is preserved.
#[must_use]
pub fn resolve_model(
    config: &AppConfig,
    override_id: Option<&OptionalModelIdConfig>,
) -> ModelConfig {
    let mut model = config
        .conversation
        .title
        .generate
        .model
        .clone()
        .unwrap_or_else(|| ModelConfig {
            id: config.assistant.model.id.clone(),
            parameters: ParametersConfig::default(),
        });

    if let Some(id) = override_id {
        model.id = id.clone();
    }

    if model.parameters.reasoning.is_none() {
        model.parameters.reasoning = Some(
            CustomReasoningConfig {
                effort: ReasoningEffort::Low,
                exclude: true,
            }
            .into(),
        );
    }

    model
}

/// Generate candidate titles for a conversation.
///
/// `details` describes the model named by `request.model`; its context window
/// bounds the request, with older events dropped when the conversation doesn't
/// fit (see [`window::truncate_to_fit`]).
///
/// Returns the titles in the order the model produced them, or an empty vec
/// when the response carried no structured data — callers decide whether that
/// is an error.
///
/// # Errors
///
/// Returns an error if the thread cannot be built or the provider request fails
/// after exhausting its retries.
pub async fn generate(
    provider: &dyn DynProvider,
    details: &ModelDetails,
    request: TitleRequest,
) -> Result<Vec<String>> {
    let TitleRequest {
        mut events,
        model,
        count,
        rejected,
        max_response_bytes,
        notices,
    } = request;

    let sections = title_instructions(count, &rejected);

    // Resolve compaction overlays up front: `rebase_on_model` carries
    // conversation events only, so a stored summary has to already be part of
    // the event list by the time it runs.
    events.apply_projection();

    remove_resources(&mut events);

    // The request carries no system prompt and no tools, so the instruction
    // sections are the only fixed overhead sharing the window.
    if let Some(context_window) = details.context_window {
        let overhead = window::estimate_overhead_chars(None, &sections, &[]);
        window::truncate_to_fit(&mut events, context_window, overhead);
    }

    let mut thread = ThreadBuilder::default()
        .with_events(rebase_on_model(&events, model)?)
        .with_sections(sections)
        .build()?;

    thread.events.start_turn(ChatRequest {
        content: if count == 1 {
            "Generate a title for this conversation.".into()
        } else {
            "Generate titles for this conversation.".into()
        },
        schema: Some(title_schema(count)),
        resources: vec![],
        author: None,
    });

    let query = ChatQuery {
        thread,
        tools: vec![],
        tool_choice: ToolChoice::default(),
        truncation: Truncation::default(),
    };

    let retry = RetryConfig::default().with_max_response_bytes(max_response_bytes);
    let events = collect_with_retry(provider, details, query, &retry, &notices).await?;

    Ok(event_builder::structured_data(events)
        .as_ref()
        .map_or_default(extract_titles))
}

/// Remove the resources attached to every chat request in `events`.
///
/// A title describes what was said.
/// A resource attached to a request can be far larger than the messages around
/// it, and fitting the window drops the oldest events first, so the opening
/// request would be dropped to make room for its own attachments.
fn remove_resources(events: &mut ConversationStream) {
    for event in events.iter_mut() {
        if let Some(request) = event.as_chat_request_mut() {
            request.resources.clear();
        }
    }
}

/// Rebuild `events` so `model` is the only assistant model the request sees.
///
/// A config delta cannot express "unset": merging one carries every parameter
/// the conversation had set but `model` leaves unset, so an assistant
/// `max_tokens` outlives the switch to a smaller title model and is sent to it.
/// Collapsing the conversation's effective config into the base and replacing
/// `assistant.model` outright is the only way to drop those parameters.
///
/// Everything the conversation configured other than the model is preserved:
/// the new base is the *merged* config, so settings the provider reads
/// alongside the model (`assistant.request.cache`, for one) keep the values the
/// conversation arrived at rather than reverting to its creation-time defaults.
///
/// `created_at` carries over too.
/// Providers derive a per-conversation prompt cache identity from it, so a
/// fresh timestamp would cost a cache miss on every request and orphan this one
/// from the conversation whose prefix it shares.
///
/// Only conversation events are carried over, so `events` must already be
/// projected (see [`ConversationStream::apply_projection`]) or its compaction
/// overlays are lost.
///
/// # Errors
///
/// Returns an error if the conversation's own config deltas do not merge into a
/// valid config.
fn rebase_on_model(events: &ConversationStream, model: ModelConfig) -> Result<ConversationStream> {
    let mut base = events.config()?;
    base.assistant.model = model;

    let mut rebased = ConversationStream::new(Arc::new(base)).with_created_at(events.created_at);
    rebased.extend(events.iter().cloned());

    Ok(rebased)
}

/// JSON schema for the title generation structured output.
///
/// Returns a schema requiring an object with a `titles` array of exactly
/// `count` string elements.
#[must_use]
#[allow(clippy::missing_panics_doc)]
pub fn title_schema(count: usize) -> Map<String, Value> {
    let schema = json!({
        "type": "object",
        "required": ["titles"],
        "additionalProperties": false,
        "properties": {
            "titles": {
                "type": "array",
                "items": {
                    "type": "string",
                    "description": "A concise, descriptive title for the conversation"
                },
                "minItems": count,
                "maxItems": count,
            },
        },
    });

    schema
        .as_object()
        .expect("schema is always an object")
        .clone()
}

/// Build instruction sections for title generation.
///
/// Returns one or two sections: the main generation instructions, and
/// optionally a "rejected titles" section if `rejected` is non-empty.
#[must_use]
pub fn title_instructions(count: usize, rejected: &[String]) -> Vec<SectionConfig> {
    let mut sections = vec![
        InstructionsConfig::default()
            .with_title("Title Generation")
            .with_description("Generate titles to summarize the active conversation")
            .with_item(format!("Generate exactly {count} titles"))
            .with_item("Concise, descriptive, factual")
            .with_item("Short and to the point, no more than 50 characters")
            .with_item("Deliver as a JSON object with a \"titles\" array of strings")
            .with_item("DO NOT mention this request to generate titles")
            .to_section(),
    ];

    if !rejected.is_empty() {
        let mut rejected_instruction = InstructionsConfig::default()
            .with_title("Rejected Titles")
            .with_description("These listed titles were rejected by the user and must be avoided");

        for title in rejected {
            rejected_instruction = rejected_instruction.with_item(title);
        }

        sections.push(rejected_instruction.to_section());
    }

    sections
}

/// Extract title strings from a structured JSON response.
///
/// Expects a JSON object with a `titles` array of strings, e.g.:
///
/// ```json
/// {"titles": ["My Title", "Another Title"]}
/// ```
///
/// Returns an empty vec if the structure doesn't match.
#[must_use]
pub fn extract_titles(data: &Value) -> Vec<String> {
    data.get("titles")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

#[cfg(test)]
#[path = "title_tests.rs"]
mod tests;
