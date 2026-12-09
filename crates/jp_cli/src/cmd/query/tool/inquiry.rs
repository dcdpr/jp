//! Structured inquiry support for tool execution.
//!
//! When a tool requires additional input with `QuestionTarget::Assistant`, the
//! `ToolCoordinator` spawns an async inquiry task that makes a structured
//! output request to the LLM, extracts the answer, and sends it back via the
//! event channel.
//! The tool is then re-executed with the answer.
//!
//! This module provides:
//!
//! - Schema generation and answer extraction
//! - The [`InquiryBackend`] trait for testability
//! - [`LlmInquiryBackend`] for real LLM calls
//!
//! See `docs/architecture/stateful-tool-inquiries.md` for the full design.

use std::sync::Arc;

use futures::future::BoxFuture;
use indexmap::IndexMap;
use jp_attachment::Attachment;
use jp_config::{
    PartialAppConfig,
    assistant::{PartialAssistantConfig, sections::SectionConfig, tool_choice::ToolChoice},
    model::{PartialModelConfig, id::ModelIdConfig},
};
use jp_conversation::{ConversationStream, event::ChatRequest, thread::Thread};
use jp_llm::{
    DynProvider,
    error::StreamErrorKind,
    event::{Event, NoticeSink},
    event_builder::structured_data,
    model::ModelDetails,
    query::{ChatQuery, Truncation},
    retry::{RetryConfig, collect_with_retry},
    window,
};
use jp_tool::{AnswerType, Question, ToolDefinition};
use serde_json::{Map, Value, json};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Create the stream-correlation inquiry ID for a tool-call question.
///
/// Format: `<tool_call_id>.<question_id>.<attempt>`, unique per attempt within
/// the turn (`attempt` is the 1-indexed per-`(tool_call_id, question_id)`
/// counter from `TurnState`).
/// The tool name is not included because it's already stored in the
/// `InquirySource` of the `InquiryRequest` event.
pub fn tool_call_inquiry_id(tool_call_id: &str, question_id: &str, attempt: usize) -> String {
    format!("{tool_call_id}.{question_id}.{attempt}")
}

/// Create a JSON schema for a structured inquiry.
///
/// The schema is stable per answer type for prompt cache reuse.
pub fn create_inquiry_schema(question: &Question) -> Map<String, Value> {
    let answer_schema = match &question.answer_type {
        AnswerType::Boolean => json!({
            "type": "boolean"
        }),
        AnswerType::Select { options } => json!({
            "type": "string",
            "enum": options
        }),
        AnswerType::Text | AnswerType::Secret => json!({
            "type": "string"
        }),
    };

    Map::from_iter([
        ("type".into(), json!("object")),
        (
            "properties".into(),
            json!({
                "answer": answer_schema
            }),
        ),
        ("required".into(), json!(["answer"])),
        ("additionalProperties".into(), json!(false)),
    ])
}

/// Error type for inquiry operations.
#[derive(Debug, thiserror::Error)]
pub enum InquiryError {
    /// The LLM provider returned an error.
    #[error("LLM provider error: {0}")]
    Provider(#[from] jp_llm::Error),

    /// The model the inquiry is sent to cannot be used: its provider could not
    /// be set up, or its details could not be looked up.
    #[error("Inquiry model {model} is unusable: {source}")]
    ModelUnusable { model: String, source: Unusable },

    /// The inquiry was cancelled (e.g. Ctrl+C).
    #[error("Inquiry cancelled")]
    Cancelled,

    /// The LLM response did not contain structured data.
    #[error("No structured data in the LLM response")]
    MissingStructuredData,

    /// The structured response did not contain a valid answer.
    #[error("Failed to extract answer from structured response: {reason}")]
    AnswerExtraction {
        /// What went wrong during extraction.
        reason: String,
    },

    /// A catch-all for other errors (primarily used by mock backends).
    #[error("{0}")]
    #[allow(dead_code, reason = "used by MockInquiryBackend in tests")]
    Other(String),
}

impl InquiryError {
    /// Whether the model could not be reached at all, as opposed to answering
    /// badly or being cancelled.
    ///
    /// A response cut off at an output limit came from a model that was
    /// reached, so it counts as a bad answer.
    fn is_unreachable(&self) -> bool {
        match self {
            Self::Provider(jp_llm::Error::Stream(error)) => !matches!(
                error.kind,
                StreamErrorKind::OutputLimit | StreamErrorKind::MaxOutputTokens
            ),
            Self::Provider(_) | Self::ModelUnusable { .. } => true,
            _ => false,
        }
    }

    /// What went wrong, without naming the model.
    fn cause(&self) -> String {
        match self {
            Self::Provider(error) => error.to_string(),
            Self::ModelUnusable { source, .. } => source.to_string(),
            error => error.to_string(),
        }
    }
}

/// Abstraction over how inquiries are resolved.
///
/// The real implementation ([`LlmInquiryBackend`]) makes a structured output
/// call to an LLM provider.
/// Tests use `MockInquiryBackend` to return pre-configured answers without
/// network calls.
///
/// Implement this trait, writing `inquire` as an `async fn`.
/// The turn loop holds the backend as `Arc<dyn DynInquiryBackend>`, which every
/// `InquiryBackend` implements.
pub trait InquiryBackend: Send + Sync {
    /// Resolve an inquiry and return the answer.
    ///
    /// `events` is an owned conversation stream (cloned just-in-time by the
    /// caller).
    /// The implementation appends temporary events, builds a thread, makes the
    /// LLM call, and extracts the answer.
    ///
    /// `inquiry_id` is an opaque correlation ID for logging.
    /// `tool_name` identifies the tool that needs input.
    /// `question` describes the expected answer type and text.
    fn inquire(
        &self,
        events: ConversationStream,
        inquiry_id: &str,
        tool_name: &str,
        question: &Question,
        cancellation_token: CancellationToken,
    ) -> impl Future<Output = Result<Value, InquiryError>> + Send;
}

/// An [`InquiryBackend`] behind a pointer: `Arc<dyn DynInquiryBackend>`.
///
/// Every `InquiryBackend` implements this trait, and [`inquire`] does what
/// [`InquiryBackend::inquire`] does, returning a boxed future.
/// Implement [`InquiryBackend`], not this trait.
///
/// [`inquire`]: Self::inquire
pub trait DynInquiryBackend: Send + Sync {
    fn inquire<'a>(
        &'a self,
        events: ConversationStream,
        inquiry_id: &'a str,
        tool_name: &'a str,
        question: &'a Question,
        cancellation_token: CancellationToken,
    ) -> BoxFuture<'a, Result<Value, InquiryError>>;
}

impl<T: InquiryBackend> DynInquiryBackend for T {
    fn inquire<'a>(
        &'a self,
        events: ConversationStream,
        inquiry_id: &'a str,
        tool_name: &'a str,
        question: &'a Question,
        cancellation_token: CancellationToken,
    ) -> BoxFuture<'a, Result<Value, InquiryError>> {
        Box::pin(InquiryBackend::inquire(
            self,
            events,
            inquiry_id,
            tool_name,
            question,
            cancellation_token,
        ))
    }
}

/// Why a model cannot be used, shared by every inquiry that asks it.
pub type Unusable = Arc<dyn std::error::Error + Send + Sync>;

/// The model an inquiry is sent to, and its provider.
///
/// A model whose details the turn does not already have is looked up from its
/// provider when the first inquiry needs it: the lookup can be a network round
/// trip, and most turns ask no inquiry at all.
/// The outcome is kept, a failure included, so the inquiries after it neither
/// wait on the lookup nor repeat a failure.
/// Clones share the outcome.
#[derive(Clone)]
pub struct InquiryModel {
    id: ModelIdConfig,
    provider: Result<Arc<dyn DynProvider>, Unusable>,
    details: Arc<OnceCell<Result<ModelDetails, Unusable>>>,
}

impl InquiryModel {
    /// A model whose details are already known.
    #[must_use]
    pub fn known(provider: Arc<dyn DynProvider>, details: ModelDetails) -> Self {
        Self {
            id: details.id.clone(),
            provider: Ok(provider),
            details: Arc::new(OnceCell::new_with(Some(Ok(details)))),
        }
    }

    /// A model looked up from its provider on first use.
    ///
    /// `provider` is the error constructing it failed with, when it did.
    #[must_use]
    pub fn deferred(provider: Result<Arc<dyn DynProvider>, Unusable>, id: ModelIdConfig) -> Self {
        Self {
            id,
            provider,
            details: Arc::new(OnceCell::new()),
        }
    }

    /// The model's ID.
    #[must_use]
    pub const fn id(&self) -> &ModelIdConfig {
        &self.id
    }

    /// The provider and the model's details, looked up unless already known.
    async fn resolve(&self) -> Result<(&dyn DynProvider, &ModelDetails), InquiryError> {
        let unusable = |source: &Unusable| InquiryError::ModelUnusable {
            model: self.id.to_string(),
            source: Arc::clone(source),
        };

        let provider = self.provider.as_ref().map_err(unusable)?;
        let details = self
            .details
            .get_or_init(|| async {
                let details = provider
                    .model_details(&self.id.name)
                    .await
                    .map_err(|error| Arc::new(error) as Unusable)?;

                if details.structured_output == Some(false) {
                    warn!(
                        model = %self.id,
                        "Inquiry model does not support structured output. Inquiry responses \
                         may be unreliable.",
                    );
                }

                Ok(details)
            })
            .await
            .as_ref()
            .map_err(unusable)?;

        Ok((provider.as_ref(), details))
    }
}

/// The model an inquiry is asked on when its own cannot be reached: the main
/// assistant's.
pub struct InquiryFallback {
    provider: Arc<dyn DynProvider>,
    model: ModelDetails,

    /// The main assistant's model settings, which replace the inquiry model's
    /// in the request's config: parameters tuned for one model need not suit
    /// another.
    settings: PartialModelConfig,
}

impl InquiryFallback {
    #[must_use]
    pub const fn new(
        provider: Arc<dyn DynProvider>,
        model: ModelDetails,
        settings: PartialModelConfig,
    ) -> Self {
        Self {
            provider,
            model,
            settings,
        }
    }
}

/// One question put to a model, everything but the model itself.
#[derive(Clone, Copy)]
struct Asked<'a> {
    config: &'a InquiryConfig,
    inquiry_id: &'a str,
    tool_name: &'a str,
    question: &'a Question,
    cancellation_token: &'a CancellationToken,
}

/// Fully-resolved configuration for a single inquiry call.
///
/// Built at turn start from the three-layer merge: per-question
/// `PartialAssistantConfig` → global inquiry config → main assistant config.
pub struct InquiryConfig {
    pub model: InquiryModel,
    pub system_prompt: Option<String>,
    pub sections: Vec<SectionConfig>,

    /// Output ceiling for the inquiry request, from
    /// `conversation.inquiry.assistant.request.max_response_bytes`.
    /// `None` leaves the response unbounded.
    pub max_response_bytes: Option<u64>,

    /// The effective assistant settings for this inquiry, applied to the
    /// request's stream as a config delta.
    ///
    /// Providers read model parameters and the caching policy from the stream's
    /// config rather than from the fields above, so anything the inquiry
    /// configures beyond the model id has to reach them this way.
    pub assistant: PartialAssistantConfig,
}

/// Resolves inquiries by making structured output calls to an LLM provider.
///
/// Holds a default [`InquiryConfig`] (from the global inquiry config merged
/// with the parent assistant config) and optional per-question overrides.
/// The parent turn's tool definitions and attachments are shared across all
/// inquiries.
pub struct LlmInquiryBackend {
    default_config: InquiryConfig,

    /// Per-question overrides keyed by `(tool_name, question_id)`.
    /// Built at turn start from `QuestionTarget::Assistant(config)` entries in
    /// the active tool configs.
    overrides: IndexMap<(String, String), InquiryConfig>,

    /// Attachments from the parent turn (shared across all inquiries).
    attachments: Vec<Attachment>,

    /// Tool definitions from the parent turn.
    ///
    /// Included in the inquiry request (with `ToolChoice::None`) so that the
    /// Anthropic prompt cache prefix matches the normal turn requests.
    tools: Vec<ToolDefinition>,

    /// Where each inquiry's provider notices go, such as a switch onto another
    /// credential.
    notices: NoticeSink,

    /// Where an inquiry is asked again when its model cannot be reached.
    /// `None` fails the tool call instead.
    fallback: Option<InquiryFallback>,
}

impl LlmInquiryBackend {
    /// A backend that fails a tool call whose inquiry model cannot be reached.
    #[must_use]
    pub fn new(
        default_config: InquiryConfig,
        overrides: IndexMap<(String, String), InquiryConfig>,
        attachments: Vec<Attachment>,
        tools: Vec<ToolDefinition>,
        notices: NoticeSink,
    ) -> Self {
        Self {
            default_config,
            overrides,
            attachments,
            tools,
            notices,
            fallback: None,
        }
    }

    /// Ask `fallback` an inquiry whose own model cannot be reached.
    #[must_use]
    pub fn with_fallback(mut self, fallback: Option<InquiryFallback>) -> Self {
        self.fallback = fallback;
        self
    }

    /// Look up the effective config for this tool/question pair.
    ///
    /// Returns the per-question override when one exists, otherwise the default
    /// built from the global inquiry config merged with the parent assistant.
    pub(crate) fn config_for(&self, tool_name: &str, question_id: &str) -> &InquiryConfig {
        self.overrides
            .get(&(tool_name.to_owned(), question_id.to_owned()))
            .unwrap_or(&self.default_config)
    }
}

impl InquiryBackend for LlmInquiryBackend {
    async fn inquire(
        &self,
        events: ConversationStream,
        inquiry_id: &str,
        tool_name: &str,
        question: &Question,
        cancellation_token: CancellationToken,
    ) -> Result<Value, InquiryError> {
        let config = self.config_for(tool_name, question.id.as_str());
        let asked = Asked {
            config,
            inquiry_id,
            tool_name,
            question,
            cancellation_token: &cancellation_token,
        };
        // Asking the main model in place of itself would only repeat the
        // failure.
        let fallback = self
            .fallback
            .as_ref()
            .filter(|fallback| fallback.model.id != *config.model.id());
        let retry = fallback.map(|_| events.clone());

        let error = match self.ask_inquiry_model(&asked, events).await {
            Err(error) if error.is_unreachable() => error,
            result => return result,
        };
        warn!(
            model = %config.model.id(),
            fallback = fallback.map(|fallback| fallback.model.id.to_string()),
            error = error.cause(),
            "Inquiry model could not be reached."
        );

        let (Some(fallback), Some(events)) = (fallback, retry) else {
            return Err(error);
        };
        let assistant = PartialAssistantConfig {
            model: fallback.settings.clone(),
            ..config.assistant.clone()
        };
        self.ask(
            &asked,
            fallback.provider.as_ref(),
            &fallback.model,
            assistant,
            events,
        )
        .await
    }
}

impl LlmInquiryBackend {
    /// Ask the inquiry's own model.
    async fn ask_inquiry_model(
        &self,
        asked: &Asked<'_>,
        events: ConversationStream,
    ) -> Result<Value, InquiryError> {
        let (provider, model) = tokio::select! {
            biased;
            () = asked.cancellation_token.cancelled() => return Err(InquiryError::Cancelled),
            resolved = asked.config.model.resolve() => resolved?,
        };

        self.ask(
            asked,
            provider,
            model,
            asked.config.assistant.clone(),
            events,
        )
        .await
    }

    /// Put the question to `model` on `provider`, applying `assistant` to the
    /// request's config.
    async fn ask(
        &self,
        asked: &Asked<'_>,
        provider: &dyn DynProvider,
        model: &ModelDetails,
        assistant: PartialAssistantConfig,
        events: ConversationStream,
    ) -> Result<Value, InquiryError> {
        let Asked {
            config,
            inquiry_id,
            tool_name,
            question,
            cancellation_token,
        } = *asked;

        info!(
            inquiry_id,
            tool_name,
            model = model.name(),
            question_id = %question.id,
            question_type = ?question.answer_type,
            question_text = %question.text,
            "Structured inquiry initiated",
        );

        let query = self.query(asked, model, assistant, events);
        let retry_config =
            RetryConfig::default().with_max_response_bytes(config.max_response_bytes);
        let llm_events = tokio::select! {
            biased;
            () = cancellation_token.cancelled() => {
                return Err(InquiryError::Cancelled);
            }
            result = collect_with_retry(
                provider,
                model,
                query,
                &retry_config,
                &self.notices,
            ) => {
                result?
            }
        };

        answer(inquiry_id, llm_events)
    }

    /// Drop older events when `model` has a smaller context window than the
    /// conversation has accumulated.
    fn fit_to_window(
        &self,
        config: &InquiryConfig,
        model: &ModelDetails,
        events: &mut ConversationStream,
    ) {
        let Some(context_window) = model.context_window else {
            return;
        };

        let overhead = window::estimate_overhead_chars(
            config.system_prompt.as_deref(),
            &config.sections,
            &self.attachments,
            &self.tools,
        );
        window::truncate_to_fit(events, context_window, overhead);
    }

    /// The request that puts the question to `model`, with `assistant` applied
    /// to the conversation's config.
    fn query(
        &self,
        asked: &Asked<'_>,
        model: &ModelDetails,
        assistant: PartialAssistantConfig,
        mut events: ConversationStream,
    ) -> ChatQuery {
        let Asked {
            config,
            tool_name,
            question,
            ..
        } = *asked;

        // Sanitize the cloned stream to fix structural invariants before
        // sending to the provider. In particular, this adds synthetic
        // ToolCallResponses for any concurrent tool calls that haven't
        // completed yet (their ToolCallRequests are in the stream but
        // the responses aren't).
        events.sanitize();

        self.fit_to_window(config, model, &mut events);

        mark_cache_breakpoint(&mut events);

        // Providers read model parameters and the caching policy from the
        // stream's config, so the inquiry's assistant settings are appended as
        // a config delta. Without this an inquiry silently runs with the parent
        // assistant's temperature, cache policy, and everything else the
        // provider reads from there.
        //
        // A delta rather than a rebased base config: it applies on top of the
        // conversation's own deltas without discarding them.
        {
            let mut delta = PartialAppConfig::empty();
            delta.assistant = assistant;
            events.add_config_delta(delta);
        }

        // Append the user-facing question with the structured output schema.
        // The caller is responsible for any context events (e.g. a
        // ToolCallResponse) that should precede this in the stream.
        events.start_turn(ChatRequest {
            content: inquiry_prompt(tool_name, question),
            schema: Some(create_inquiry_schema(question)),
            author: None,
        });

        let thread = Thread {
            system_prompt: config.system_prompt.clone(),
            sections: config.sections.clone(),
            attachments: self.attachments.clone(),
            events,
        };

        ChatQuery {
            thread,
            tools: self.tools.clone(),
            tool_choice: ToolChoice::None,
            truncation: Truncation::Allowed,
        }
    }
}

/// Tag the second-to-last provider-visible event with a cache breakpoint hint.
///
/// The last provider-visible event is the synthetic `ToolCallResponse` ("Tool
/// paused: ...") added by `spawn_inquiry`, which has a unique tool call ID per
/// inquiry.
/// Tagging the event before it makes providers cache the stable prefix and not
/// the per-inquiry tail, so several inquiries to the same model within a turn
/// share the cached prefix.
fn mark_cache_breakpoint(events: &mut ConversationStream) {
    let target_idx = second_last_visible_event_index(events);
    if let Some(idx) = target_idx
        && let Some(event) = events.iter_mut().nth(idx)
    {
        event.add_metadata_field(jp_conversation::event::CACHE_BREAKPOINT_KEY, true);
    }
}

/// The answer in a structured inquiry response.
fn answer(inquiry_id: &str, llm_events: Vec<Event>) -> Result<Value, InquiryError> {
    let mut structured_data =
        structured_data(llm_events).ok_or(InquiryError::MissingStructuredData)?;

    info!(
        inquiry_id,
        answer = %structured_data,
        "Structured inquiry completed",
    );

    // A literal `null` answer is rejected here rather than recorded: it is
    // never a meaningful answer, and `InquiryResponse::answered` refuses null
    // values.
    structured_data
        .get_mut("answer")
        .map(Value::take)
        .filter(|answer| !answer.is_null())
        .ok_or_else(|| {
            let reason = format!(
                "missing or null 'answer' field in structured response: {}",
                serde_json::to_string(&structured_data).unwrap_or_else(|_| "<unparsable>".into())
            );

            tracing::warn!(
                inquiry_id,
                raw_data = %structured_data,
                %reason,
                "Inquiry answer extraction failed",
            );

            InquiryError::AnswerExtraction { reason }
        })
}

/// The request text that puts `question` to the assistant.
///
/// The question's preamble comes first: it is the tool's supporting material,
/// and can describe arguments the conversation doesn't show, since arguments
/// the user edited at the approval prompt never reach the stream.
fn inquiry_prompt(tool_name: &str, question: &Question) -> String {
    let asked = match &question.pre_amble {
        Some(pre_amble) => format!("{pre_amble}\n\n{}", question.text),
        None => question.text.clone(),
    };

    // The request carries the turn's tool definitions for prompt caching, and
    // the history shows the tool being called, so a model left to guess reads
    // the question as a cue to call the tool again. Saying plainly that it
    // cannot, and that only the answer is wanted, keeps the reply to the value
    // the tool asked for.
    format!(
        "The tool `{tool_name}` asked a question before it can continue.\n\n{asked}\n\nYou cannot \
         call tools here. Reply with only the answer to this question, based on the conversation \
         so far.",
    )
}

/// Find the iteration index of the second-to-last provider-visible event.
///
/// Returns `None` if there are fewer than two visible events.
fn second_last_visible_event_index(events: &ConversationStream) -> Option<usize> {
    let mut last = None;
    let mut second_last = None;

    for (i, event) in events.iter().enumerate() {
        if event.kind.is_provider_visible() {
            second_last = last;
            last = Some(i);
        }
    }

    second_last
}

#[cfg(test)]
pub(crate) mod tests;
