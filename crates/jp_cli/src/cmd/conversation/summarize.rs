//! LLM-assisted conversation summarization for compaction.

use jp_config::{
    AppConfig, PartialAppConfig, ToPartial as _, conversation::compaction::SummaryConfig,
    model::id::ModelIdConfig,
};
use jp_conversation::{
    Compaction, ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse},
    thread::ThreadBuilder,
};
use jp_llm::{
    DynProvider, StreamErrorKind,
    event::{Event, EventPatch, FinishReason, NoticeSink, record_patches},
    event_builder::EventBuilder,
    model::ModelDetails,
    provider,
    query::Truncation,
    retry::{RetryConfig, collect_with_retry},
};
use tracing::debug;

use crate::error::{Error, Result};

const DEFAULT_INSTRUCTIONS: &str = "\
Summarize the preceding conversation for continuity. The summary will replace the original \
                                    messages, so it must be self-contained.

Preserve:
- File paths and code structures discussed
- Key decisions and their rationale
- Errors encountered and how they were resolved
- Current task state and next steps
- Any constraints or requirements established

Be concise but thorough. The reader should be able to continue the conversation without having \
                                    seen the original messages.";

/// Generate a summary of the given conversation events using an LLM.
///
/// The summary is a plain text string suitable for storing in a
/// `SummaryPolicy`.
///
/// `policies` is the mechanical compaction the same rule produces for this
/// range.
/// The summarizer reads the range as those policies leave it, so a rule that
/// strips reasoning summarizes a range without reasoning in it.
/// It reads the range's stored events otherwise, not the conversation's
/// projection: an older compaction over the same turns is another rule's
/// opinion, and a summary standing in for these turns is built from what they
/// actually hold.
///
/// The provider's notices, such as a switch onto another credential, go to
/// `notices`.
pub async fn generate_summary(
    events: &ConversationStream,
    range_from: usize,
    range_to: usize,
    policies: &Compaction,
    summary_cfg: Option<&SummaryConfig>,
    app_cfg: &AppConfig,
    notices: &NoticeSink,
) -> Result<String> {
    let model = summary_cfg
        .and_then(|c| c.model.clone())
        .unwrap_or_else(|| app_cfg.assistant.model.clone());

    // Aliases are resolved by `AppConfig::resolve_aliases` (including compaction
    // summary models) before we get here, so `resolved()` only fails for a
    // missing model. The owned id is reused for provider lookup below.
    let model_id = model.id.resolved()?.clone();

    let mut stream = build_range_stream(events, range_from, range_to, policies);

    // Override the full assistant model (id plus parameters) so a
    // summary-specific model can also set max tokens, temperature, reasoning,
    // and provider-specific parameters — not just the model id.
    let mut partial = PartialAppConfig::empty();
    partial.assistant.model = model.to_partial();
    stream.add_config_delta(partial);

    let instructions = summary_cfg
        .and_then(|c| c.instructions.as_deref())
        .unwrap_or(DEFAULT_INSTRUCTIONS);

    // Extra context is supplementary guidance for this one summary, so it rides
    // on the user turn rather than replacing the (cache-friendly) system prompt.
    let context = summary_cfg
        .and_then(|c| c.context.as_deref())
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let user_message = match context {
        Some(context) => {
            format!("Summarize the conversation above.\n\nAdditional context: {context}")
        }
        None => "Summarize the conversation above.".to_owned(),
    };

    let provider = provider::get_provider(model_id.provider, &app_cfg.providers.llm)?;
    let model_details = provider.model_details(&model_id.name).await?;

    summarize_stream(
        provider.as_ref(),
        &model_details,
        &model_id,
        stream,
        instructions,
        &user_message,
        app_cfg.assistant.request.max_response_bytes.bytes(),
        notices,
    )
    .await
}

/// Request a summary of `stream`, honouring provider rebuild requests.
///
/// A provider that answers with [`FinishReason::Retry`] supplies patches that
/// make the request acceptable; each round applies them to `stream` and
/// resends.
/// Providers degrade a bounded subset of bad events per round (see Anthropic's
/// `build_thinking_patches` and Google's `build_thought_signature_patch`), so a
/// stream carrying several bad events legitimately needs several rounds.
///
/// The loop terminates because every round requires at least one applied patch,
/// and the only action available (`RemoveMetadata`) strictly shrinks a finite
/// set of metadata entries.
/// A round that changes nothing ends it.
async fn summarize_stream(
    provider: &dyn DynProvider,
    model_details: &ModelDetails,
    model_id: &ModelIdConfig,
    mut stream: ConversationStream,
    instructions: &str,
    user_message: &str,
    max_response_bytes: Option<u64>,
    notices: &NoticeSink,
) -> Result<String> {
    let retry_config = RetryConfig::default().with_max_response_bytes(max_response_bytes);

    loop {
        let thread = ThreadBuilder::default()
            .with_events(stream.clone())
            .with_system_prompt(instructions.to_owned())
            .build()?;

        let mut thread_events = thread.events.clone();
        thread_events.start_turn(ChatRequest::from(user_message.to_owned()));

        let query = jp_llm::query::ChatQuery {
            thread: jp_conversation::thread::Thread {
                events: thread_events,
                ..thread
            },
            tools: vec![],
            tool_choice: jp_config::assistant::tool_choice::ToolChoice::default(),
            // The summary is stored as standing for every turn in the range,
            // so a provider that quietly dropped part of the request would
            // hand back a summary covering less than it claims.
            truncation: Truncation::Forbidden,
        };

        let llm_events = collect_with_retry(provider, model_details, query, &retry_config, notices)
            .await
            .map_err(|error| summarize_error(model_id, error))?;

        let patches = match summarize_events(llm_events) {
            StreamOutcome::Summary(summary) => return Ok(summary),
            StreamOutcome::Unusable(reason) => {
                return Err(Error::Summarize {
                    model: model_id.to_string(),
                    reason,
                });
            }
            StreamOutcome::Retry(patches) => patches,
        };

        // The patches target events in the local range stream, so applying them
        // here leaves the stored conversation untouched: repairing the user's
        // history is the query loop's job, not a side effect of summarizing.
        let applied = record_patches(&mut stream, &patches);
        if applied == 0 {
            return Err(Error::Summarize {
                model: model_id.to_string(),
                reason: "the provider asked to rebuild the request but sent no fix that changed \
                         it, so resending would fail the same way"
                    .to_owned(),
            });
        }

        debug!(
            applied,
            "Provider requested a rebuild; patched the summarizer stream and resending."
        );
    }
}

/// Map a provider error into a summarization failure.
///
/// A request the provider rejected as too large becomes [`Error::Summarize`],
/// keeping the provider's message — which reports the request's real token
/// count against the model's window — and adding the two ways to get under it.
/// Every other error takes its standard conversion.
fn summarize_error(model_id: &ModelIdConfig, error: jp_llm::Error) -> Error {
    match error {
        jp_llm::Error::Stream(stream) if stream.kind == StreamErrorKind::ContextWindowExceeded => {
            Error::Summarize {
                model: model_id.to_string(),
                reason: format!(
                    "{}; compact a smaller range (`--from`/`--to`) or summarize with a \
                     larger-window model",
                    stream.message()
                ),
            }
        }
        error => error.into(),
    }
}

/// What one completed summarizer stream yielded.
#[derive(Debug, PartialEq)]
enum StreamOutcome {
    /// Usable summary text.
    Summary(String),

    /// The provider wants the request rebuilt and sent again, after applying
    /// these patches to the events it was built from.
    Retry(Vec<EventPatch>),

    /// Nothing usable came back; the string explains why.
    Unusable(String),
}

/// Reduce one summarizer stream to its outcome.
///
/// Only a stream that both finishes with [`FinishReason::Completed`] and
/// carries message text yields a summary.
/// Every other terminal reason is unusable even when text was streamed first: a
/// truncated or declined response would otherwise be stored as the summary and
/// replace the turns it was meant to stand in for, silently dropping whatever
/// the model never got to.
///
/// This covers a response the model cut short.
/// A request the *provider* cut short arrives here as an ordinary
/// [`FinishReason::Completed`] and is indistinguishable from a complete one, so
/// that half is prevented when the request is built, by asking for
/// [`Truncation::Forbidden`].
fn summarize_events(events: Vec<Event>) -> StreamOutcome {
    let mut builder = EventBuilder::new();
    let mut flushed = Vec::new();
    let mut patches = Vec::new();
    let mut finish = None;
    for event in events {
        match event {
            Event::Part {
                index,
                part,
                metadata,
            } => {
                builder.handle_part(index, part, metadata);
            }
            Event::Flush { index, metadata } => {
                // A summary is message text; a rejected tool call adds none.
                flushed.extend(builder.handle_flush(index, metadata).ok().flatten());
            }
            Event::Finished(reason) => {
                flushed.extend(builder.drain());
                finish = Some(reason);
            }
            // Providers emit patches alongside `FinishReason::Retry`; nothing
            // else consumes them on this path, so keep them for the rebuild.
            Event::Patch(mut p) => patches.append(&mut p),
            // `KeepAlive` is a liveness signal, and `collect_with_retry` has
            // already delivered every notice to its sink.
            Event::KeepAlive
            | Event::ResponseStart
            | Event::Notice(_)
            | Event::ToolCallPending { .. }
            | Event::ToolCallPendingEnd { .. } => {}
        }
    }

    if let Some(FinishReason::Retry) = finish {
        return StreamOutcome::Retry(patches);
    }

    let summary = flushed
        .into_iter()
        .filter_map(ConversationEvent::into_chat_response)
        .filter_map(|r| match r {
            ChatResponse::Message { message } => Some(message),
            _ => None,
        })
        .collect::<String>();

    if matches!(finish, Some(FinishReason::Completed)) && !summary.is_empty() {
        return StreamOutcome::Summary(summary);
    }

    StreamOutcome::Unusable(failure_reason(finish.as_ref()))
}

/// Explain why a summarization attempt produced no usable summary.
///
/// `finish` is the stream's terminal reason, or `None` when the stream ended
/// without one.
fn failure_reason(finish: Option<&FinishReason>) -> String {
    match finish {
        Some(FinishReason::Refused {
            category,
            explanation,
        }) => {
            let category = category
                .as_deref()
                .map_or_else(String::new, |c| format!(" ({c})"));
            let explanation = explanation
                .as_deref()
                .map_or_else(String::new, |e| format!(": {e}"));
            format!("the model declined to summarize this conversation{category}{explanation}")
        }
        Some(FinishReason::MaxTokens) => "the model hit its max output token limit, so any \
                                          summary it produced would be truncated"
            .to_owned(),
        Some(FinishReason::Other(value)) => {
            let detail = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            format!("the model stopped early ({detail}), so any summary it produced is incomplete")
        }
        Some(FinishReason::Retry) => "the provider asked to rebuild the request".to_owned(),
        Some(FinishReason::SchemaMismatch) => {
            "the model's response did not match the requested schema".to_owned()
        }
        Some(FinishReason::Completed) | None => "the model returned an empty response".to_owned(),
    }
}

/// Build the throwaway stream a summary request is made from.
///
/// Holds the range's conversation events plus the source's patch overlays.
/// The overlays repair metadata a provider already rejected; without them this
/// request replays the stale metadata and pays for the same repair again.
/// Overlays match by value, so copying all of them is safe: one whose target
/// falls outside the range matches nothing.
///
/// `policies` carries the range's mechanical policies, renumbered onto this
/// stream, whose turns start at zero.
/// The result is projected, so the stripping is baked into the events and the
/// request carries the stripped range, not the stored one.
/// A `policies` with no mechanical opinion projects to no change.
fn build_range_stream(
    events: &ConversationStream,
    range_from: usize,
    range_to: usize,
    policies: &Compaction,
) -> ConversationStream {
    let mut stream = ConversationStream::new(events.base_config());
    stream.extend(collect_range_events(events, range_from, range_to));

    for overlay in events.overlays() {
        stream.add_overlay(overlay.patches.clone());
    }

    // The summary belongs to the compaction being built, not to the request that
    // produces its text: carrying it here would replace the range with an
    // empty summary and leave nothing to summarize.
    stream.add_compaction(Compaction {
        from_turn: 0,
        to_turn: range_to.saturating_sub(range_from),
        summary: None,
        ..policies.clone()
    });
    stream.apply_projection();

    stream
}

/// Collect all events in the inclusive turn range `[range_from, range_to]`.
///
/// Each covered turn contributes its full event sequence, including the leading
/// `TurnStart`.
/// Out-of-range and missing turns contribute nothing.
fn collect_range_events(
    events: &ConversationStream,
    range_from: usize,
    range_to: usize,
) -> Vec<ConversationEvent> {
    events
        .iter_events_by_turn()
        .filter(|e| (range_from..=range_to).contains(&e.turn))
        .map(|e| e.event.clone())
        .collect()
}

#[cfg(test)]
#[path = "summarize_tests.rs"]
mod tests;
