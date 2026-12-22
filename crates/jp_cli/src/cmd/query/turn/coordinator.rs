use std::sync::{Arc, atomic::AtomicBool};

use jp_config::{
    PartialAppConfig, ToPartial as _,
    model::id::{ModelIdConfig, PartialModelIdOrAliasConfig},
    style::StyleConfig,
};
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse, ToolCallRequest, ToolCallResponse},
};
use jp_llm::{
    event::{Event, EventPart, FinishReason},
    event_builder::{EventBuilder, InvalidToolCall},
};
use jp_printer::Printer;
use jp_term::background::DefaultBackground;
use serde_json::Map;
use tracing::warn;

use crate::{
    cmd::query::{interrupt::InterruptAction, stream::TurnView},
    render::RenderFlow,
};

/// Phase of the turn state machine.
///
/// Represents the current phase within a single "turn" - the complete
/// interaction from user query to final assistant response, which may span
/// multiple LLM request-response cycles when tool calls are involved.
///
/// This is distinct from [`TurnState`], which holds data that persists across
/// phases (like retry counts and tool answers).
///
/// ```text
/// Idle → Streaming → Complete (no tools)
///            ↑     ↘ Executing
///            └────────┘
/// ```
///
/// [`TurnState`]: super::state::TurnState
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnPhase {
    /// No active turn.
    /// Waiting for `start_turn`.
    Idle,
    /// Receiving chunks from LLM.
    Streaming,
    /// Executing tool calls.
    Executing,
    /// Turn completed successfully (or stopped by user with "save").
    ///
    /// When a turn reaches this phase, the shell should persist the
    /// conversation and exit the turn loop.
    /// This includes both normal completion (LLM finished with no tool calls)
    /// and user-initiated stop (Ctrl+C → "Stop").
    Complete,
    /// Turn aborted by user (discard without saving).
    ///
    /// When a turn reaches this phase, the shell should exit the turn loop
    /// WITHOUT persisting.
    /// Any partial content is discarded.
    Aborted,
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnding {
    /// The assistant completed its response without interruption.
    Finished,

    /// The turn was stopped and any partial response was persisted.
    Stopped,

    /// The turn was aborted and any unpersisted partial response was discarded.
    Aborted,
}

/// Outcome returned by [`TurnCoordinator::handle_event`].
///
/// `action` describes turn-state control flow.
/// `committed` describes the conversation event, if any, that was appended
/// while handling the input.
/// Keeping these separate avoids smuggling event-builder details into the turn
/// state machine's action enum while still letting the shell react immediately
/// to newly committed tool calls.
#[derive(Debug)]
pub struct HandleEventOutcome {
    /// The next state-machine action for the shell.
    pub action: Action,

    /// The event committed while handling the input, if the shell needs to
    /// react to it immediately.
    pub committed: CommittedEvent,
}

impl HandleEventOutcome {
    fn new(action: Action) -> Self {
        Self {
            action,
            committed: CommittedEvent::None,
        }
    }

    fn committed(action: Action, committed: CommittedEvent) -> Self {
        Self { action, committed }
    }
}

/// A committed conversation event that the shell may need to react to before
/// the current provider stream finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommittedEvent {
    /// Nothing was committed.
    ///
    /// A flush for an index that buffered no parts, or one whose message was
    /// whitespace-only, reaches the shell as an event that changed nothing.
    None,

    /// Assistant content was committed: a message, reasoning, or structured
    /// output.
    ///
    /// The shell needs no payload; the distinction it draws is whether the
    /// stream moved at all.
    Content,

    /// A [`ToolCallRequest`] was committed.
    /// The shell should run the permission/preparation pipeline immediately so
    /// prompts appear at the same streaming boundary as before.
    ToolCallRequest(ToolCallRequest),

    /// A tool call whose arguments are not a JSON object was committed.
    ///
    /// The stream records the [`ToolCallRequest`] with an empty argument map.
    /// The shell must reject the call with an error response rather than
    /// executing it.
    InvalidToolCall(InvalidToolCall),
}

impl CommittedEvent {
    /// Whether anything reached the conversation stream.
    #[must_use]
    pub const fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Actions returned by the Turn Coordinator to be executed by the shell.
///
/// The coordinator is a pure state machine - it doesn't perform I/O directly.
/// Instead, it returns actions that the shell (the `run_turn_loop` loop)
/// executes.
#[derive(Debug)]
pub enum Action {
    /// Continue processing events (no action needed from shell).
    Continue,

    /// Transition to the executing phase.
    ///
    /// The actual list of tool calls to execute is derived from the
    /// conversation stream by [`build_execution_plan`], not carried here.
    /// The state machine only signals the phase transition; the shell derives
    /// the work from the durable source of truth.
    ///
    /// [`build_execution_plan`]: crate::cmd::query::tool::build_execution_plan
    ExecuteTools,

    /// Send tool responses back to the LLM (starts a new cycle).
    SendFollowUp,

    /// Discard the response and send the same request again.
    ///
    /// The turn stays in the streaming phase; the shell ends the current stream
    /// and requests a new one from the conversation as it stands.
    Resend,

    /// Turn finished successfully.
    Done,
}

/// Orchestrates a single turn of conversation with the LLM.
///
/// A turn consists of one or more cycles:
///
/// 1. User sends a query
/// 2. LLM streams a response (may include tool calls)
/// 3. If tool calls: execute them, send results, goto 2
/// 4. If no tool calls: turn complete
///
/// The coordinator manages:
///
/// - State transitions based on events
/// - Event accumulation via `EventBuilder`
/// - Chat rendering via [`ChatRenderer`]
/// - Pending tool calls for execution
///
/// It does NOT:
///
/// - Perform I/O (delegated to shell via `Action`)
/// - Execute tools (delegated to `ToolCoordinator`)
/// - Handle retries
///
/// [`ChatRenderer`]: crate::render::ChatRenderer
pub struct TurnCoordinator {
    state: TurnPhase,

    // Components
    event_builder: EventBuilder,
    view: TurnView,

    /// When set, emit each completed event as NDJSON.
    json_emitter: Option<JsonEmitter>,

    /// Structured-output and tool-call events of the current response, emitted
    /// as NDJSON once the response finishes so a provider-rejected response is
    /// never emitted.
    ///
    /// These records are emitted after the response's other NDJSON records.
    /// A tool call cannot run before its response finishes either.
    buffered_json: Vec<ConversationEvent>,

    /// Display name to stamp onto interrupt-reply [`ChatRequest`]s for
    /// transcript attribution.
    /// `None` means the request stays unattributed.
    ///
    /// [`ChatRequest`]: jp_conversation::event::ChatRequest
    author: Option<String>,

    /// Printer for chrome notices on stderr (e.g. a non-standard finish
    /// reason).
    /// Shares the view's printer, so it is suppressed in JSON mode, matching
    /// content rendering.
    printer: Arc<Printer>,

    /// Whether an interrupt transitioned the turn to [`TurnPhase::Complete`].
    ///
    /// Reset when a continuation starts a new streaming cycle.
    stopped: bool,

    /// Whether this turn has already resent the request after a schema
    /// mismatch.
    resent_after_schema_mismatch: bool,
}

impl TurnCoordinator {
    pub fn new(
        printer: Arc<Printer>,
        style: StyleConfig,
        author: Option<String>,
        assistant_name: Option<String>,
        model_id: Option<String>,
    ) -> Self {
        // In JSON mode, the renderer is unused; give it a sink so it doesn't
        // accidentally write anything.
        let (json_emitter, printer) = if printer.format().is_json() {
            (Some(JsonEmitter { printer }), Printer::sink().into())
        } else {
            (None, printer.clone())
        };

        let view = TurnView::new(
            printer.clone(),
            style,
            assistant_name,
            model_id,
            RenderFlow::Live,
        );

        Self {
            state: TurnPhase::Idle,
            event_builder: EventBuilder::new(),
            view,
            json_emitter,
            buffered_json: vec![],
            author,
            printer,
            stopped: false,
            resent_after_schema_mismatch: false,
        }
    }

    /// Start a new turn, emitting [`TurnStart`] and the user's [`ChatRequest`]
    /// into the stream in the correct order.
    ///
    /// The turn index is derived from the number of existing `TurnStart` events
    /// in the stream.
    ///
    /// Does NOT render the user's request to the terminal.
    /// The caller (e.g. `query.rs` after an editor session) is responsible for
    /// echoing the request via [`TurnView::render_user_request`] when desired
    /// — most invocations do not need an echo since the user already saw their
    /// own input on the terminal.
    ///
    /// [`TurnStart`]: jp_conversation::event::TurnStart
    pub fn start_turn(&mut self, stream: &mut ConversationStream, request: ChatRequest) {
        self.emit_json(&ConversationEvent::from(request.clone()));
        self.view.begin_turn();
        stream.start_turn(request);

        self.state = TurnPhase::Streaming;
        self.resent_after_schema_mismatch = false;
    }

    /// Process one event from a Provider stream.
    ///
    /// [`Event::Flush`] commits an indexed response to the Conversation but
    /// does not flush terminal rendering.
    /// Neither a provider aggregation boundary nor the boundary between two
    /// adjacent same-kind [`ChatResponse`] events is a Markdown boundary:
    /// consecutive responses of the same kind stay in one renderer content
    /// region until a semantic boundary such as a tool call, content-kind
    /// transition, or end of stream.
    pub fn handle_event(
        &mut self,
        stream: &mut ConversationStream,
        event: Event,
    ) -> HandleEventOutcome {
        match self.state {
            TurnPhase::Streaming => self.handle_streaming_event(stream, event),
            _ => HandleEventOutcome::new(Action::Continue),
        }
    }

    fn handle_streaming_event(
        &mut self,
        stream: &mut ConversationStream,
        event: Event,
    ) -> HandleEventOutcome {
        match event {
            Event::Part {
                index,
                part,
                metadata,
            } => {
                match &part {
                    EventPart::Message(text) => {
                        self.view
                            .render_chat_response_chunk(&ChatResponse::Message {
                                message: text.clone(),
                            });
                    }
                    EventPart::Reasoning(text) => {
                        self.view
                            .render_chat_response_chunk(&ChatResponse::Reasoning {
                                reasoning: text.clone(),
                            });
                    }
                    EventPart::Structured(chunk) => {
                        self.view
                            .render_chat_response_chunk(&ChatResponse::Structured {
                                data: serde_json::Value::String(chunk.clone()),
                            });
                    }
                    EventPart::ToolCall(_) => {
                        // Tool-call parts are forwarded to the EventBuilder
                        // below. The live tool-call boundary (the chat flush,
                        // separator shading, and tool-call transition) is owned
                        // by the turn loop, which holds the per-tool config and
                        // renderer needed to decide whether the chrome is
                        // visible.
                    }
                }

                self.event_builder.handle_part(index, part, metadata);
                HandleEventOutcome::new(Action::Continue)
            }
            Event::Flush { index, metadata } => {
                let event = match self.event_builder.handle_flush(index, metadata) {
                    Ok(Some(event)) => event,
                    Ok(None) => return HandleEventOutcome::new(Action::Continue),
                    Err(call) => return self.record_invalid_tool_call(stream, call),
                };

                // Detect tool-call requests before consuming `event`, so
                // the shell can dispatch immediately without re-inspecting
                // the stream tail. Only tool-call requests are surfaced:
                // message, reasoning, and structured output stay on the
                // hot path without cloning.
                let committed = event
                    .as_tool_call_request()
                    .cloned()
                    .map_or(CommittedEvent::Content, CommittedEvent::ToolCallRequest);

                // The provider closed this item. A structured response's `json`
                // fence is terminated here; a text-bearing one stays open, so
                // consecutive reasoning or message items form a single region.
                if event.is_chat_response() {
                    self.view.end_chat_response();
                }

                self.push_event(stream, event);
                HandleEventOutcome::committed(Action::Continue, committed)
            }
            Event::Finished(reason) => {
                // Capture tool-call buffers about to be discarded (e.g. a tool
                // call truncated by max_tokens) so the notice can name them.
                let dropped_tools = self.event_builder.incomplete_tool_calls();

                self.commit_or_discard_response(stream, &reason);

                // A turn that still owes tool execution continues this response
                // past the cycle boundary, so a separator owed by reasoning
                // stays pending for the content after the tools to shade.
                // Flushing it here would end the reasoning region on a boundary
                // the reader never sees, leaving an unshaded gap between two
                // shaded blocks whenever the tools in between render no chrome.
                if has_unresponded_tool_calls_in_current_turn(stream) {
                    self.view.flush_for_continuation();
                } else {
                    self.view.finish_response();
                }
                // The provider has stopped emitting. Switch the printer's
                // bounded-latency controller into drain mode so its
                // per-character delay holds the current pace instead of
                // slowing back up as the queue empties. The next streaming
                // cycle's first chunk resets the controller back to live
                // mode.
                self.view.signal_typewriter_drain();

                if matches!(reason, FinishReason::SchemaMismatch)
                    && !self.resent_after_schema_mismatch
                {
                    self.resent_after_schema_mismatch = true;
                    self.printer.eprintln(
                        "The model's response did not match its schema and was discarded. Sending \
                         the request again.",
                    );
                    self.prepare_continuation();
                    return HandleEventOutcome::new(Action::Resend);
                }

                // Surface a chrome line for a non-standard finish (truncation,
                // refusal, unknown stop reason), or for a clean completion
                // that answered nothing. Otherwise a model that stops after
                // reasoning ends the turn with no sign of why.
                if let Some(notice) = finish_notice(&reason, &dropped_tools) {
                    self.printer.eprintln(notice);
                } else if matches!(reason, FinishReason::Completed)
                    && !current_cycle_has_answer(stream)
                {
                    self.printer
                        .eprintln("The model finished without responding.");
                }

                HandleEventOutcome::new(self.transition_from_streaming(stream, reason))
            }

            // Patches and tool progress are handled by the caller. None of
            // these events contributes content to the conversation.
            Event::Patch(_)
            | Event::KeepAlive
            | Event::ResponseStart
            | Event::ToolCallPending { .. }
            | Event::ToolCallPendingEnd { .. } => HandleEventOutcome::new(Action::Continue),

            // A provider decision the user must see (a skipped credential, a
            // credential switch): chrome on stderr, never part of the
            // conversation.
            Event::Notice(notice) => {
                self.view.render_notice(&notice);
                HandleEventOutcome::new(Action::Continue)
            }
        }
    }

    /// Record a flushed tool call whose arguments are not a JSON object.
    ///
    /// Commits a [`ToolCallRequest`] with empty arguments and the provider's
    /// metadata so the error response has a matching request in the
    /// conversation stream.
    ///
    /// Drops the call if its ID or tool name is empty, because a response
    /// cannot be paired with an unnamed or ID-less request.
    fn record_invalid_tool_call(
        &mut self,
        stream: &mut ConversationStream,
        call: InvalidToolCall,
    ) -> HandleEventOutcome {
        if call.id.is_empty() || call.name.is_empty() {
            warn!(
                id = call.id,
                name = call.name,
                reason = %call.reason,
                "Dropping a tool call with invalid arguments and no id or name."
            );
            return HandleEventOutcome::new(Action::Continue);
        }

        let mut event = ConversationEvent::now(ToolCallRequest {
            id: call.id.clone(),
            name: call.name.clone(),
            arguments: Map::new(),
        });
        event.metadata.clone_from(&call.metadata);
        self.push_event(stream, event);

        HandleEventOutcome::committed(Action::Continue, CommittedEvent::InvalidToolCall(call))
    }

    /// Commit buffered events from the current response, or discard the
    /// response if `reason` marks it unusable.
    ///
    /// A refusal discards all assistant content from this cycle.
    /// A schema mismatch discards the entire response, including completed tool
    /// calls and buffered structured output.
    /// Any tool call already started by the tool coordinator is cancelled when
    /// the turn abandons its batch before resending.
    fn commit_or_discard_response(
        &mut self,
        stream: &mut ConversationStream,
        reason: &FinishReason,
    ) {
        match reason {
            FinishReason::Refused { .. } => {
                self.event_builder.clear();
                stream.pop_while(ConversationEvent::is_chat_response);
            }
            FinishReason::SchemaMismatch => {
                self.event_builder.clear();
                self.buffered_json.clear();
                self.view.discard_response();
                // A call's question is recorded while the response still
                // streams, so it sits between the response's events.
                // Questions from earlier rounds come before those rounds'
                // results, where the discard stops.
                stream.pop_while(|event| {
                    event.is_chat_response()
                        || event.is_tool_call_request()
                        || event.is_inquiry_request()
                        || event.is_inquiry_response()
                });
            }
            _ => {
                for event in self.event_builder.drain() {
                    self.push_event(stream, event);
                }
            }
        }
        self.flush_buffered_json();
    }

    fn transition_from_streaming(
        &mut self,
        stream: &ConversationStream,
        _reason: FinishReason,
    ) -> Action {
        // Derive "is there work to execute?" from the stream itself, not
        // from a parallel `pending_tool_calls` cache. Any unresponded
        // tool-call request in the most recent turn means there's still
        // work; the shell will derive the actual list via
        // `build_execution_plan` once it enters the executing phase.
        if has_unresponded_tool_calls_in_current_turn(stream) {
            self.state = TurnPhase::Executing;
            return Action::ExecuteTools;
        }

        self.state = TurnPhase::Complete;
        Action::Done
    }

    /// Handle tool responses and prepare for the next cycle.
    ///
    /// Adds tool responses to the conversation stream and transitions back to
    /// `Streaming` for the follow-up LLM request.
    ///
    /// # Returns
    ///
    /// - `Action::SendFollowUp` if responses were processed and a follow-up
    ///   cycle should begin.
    ///   The caller should reset `tool_choice` to `Auto`.
    /// - `Action::Continue` if not in `Executing` phase (no-op).
    pub fn handle_tool_responses(
        &mut self,
        stream: &mut ConversationStream,
        responses: Vec<ToolCallResponse>,
    ) -> Action {
        if self.state != TurnPhase::Executing {
            return Action::Continue;
        }

        for response in responses {
            self.push_event(stream, response);
        }

        // Transition back to Streaming for the follow-up cycle
        self.state = TurnPhase::Streaming;
        Action::SendFollowUp
    }

    pub fn current_phase(&self) -> TurnPhase {
        self.state
    }

    /// Return how the turn ended once it reaches [`TurnPhase::Complete`] or
    /// [`TurnPhase::Aborted`].
    ///
    /// An interrupt that arrives after the assistant has already finished
    /// leaves the ending as [`TurnEnding::Finished`].
    pub fn ending(&self) -> TurnEnding {
        match self.state {
            TurnPhase::Aborted => TurnEnding::Aborted,
            _ if self.stopped => TurnEnding::Stopped,
            _ => TurnEnding::Finished,
        }
    }

    /// Transition to [`TurnPhase::Complete`] due to an interrupt.
    fn stop(&mut self) {
        self.stopped |= self.state != TurnPhase::Complete;
        self.state = TurnPhase::Complete;
    }

    /// Returns partial assistant content from unflushed buffers, as
    /// correctly-typed responses in stream order.
    ///
    /// Used when the user interrupts (or a retry resumes) mid-stream: the
    /// reasoning and message accumulated so far are committed so the turn
    /// resumes from where it left off, with reasoning kept as reasoning rather
    /// than folded into the assistant's answer text.
    pub fn peek_partial_events(&self) -> Vec<ChatResponse> {
        self.event_builder.peek_partial_events()
    }

    /// Reset per-request state before continuing from committed partial output.
    ///
    /// The next request rebuilds the Thread with that output as continuation
    /// context.
    /// The Provider decides whether the target model accepts native assistant
    /// prefill or needs another supported wire representation.
    pub fn prepare_continuation(&mut self) {
        self.prepare_next_cycle();
        self.view.reset_for_continuation();
    }

    /// Reset per-request state before resending a request a stream error cut
    /// short.
    ///
    /// Like [`prepare_continuation`], but keeps the renderer's content region
    /// open: a retry puts nothing persistent on the terminal, so the reasoning
    /// region and the separator it owes span the boundary.
    ///
    /// [`prepare_continuation`]: Self::prepare_continuation
    pub fn prepare_retry_continuation(&mut self) {
        self.prepare_next_cycle();
        self.view.reset_for_stream_retry();
    }

    /// Drop the per-request event buffer and re-enter the streaming phase.
    fn prepare_next_cycle(&mut self) {
        // An interrupted or retried response is kept, not rejected.
        self.flush_buffered_json();
        // The committed partial response replaces these per-request buffers.
        self.event_builder = EventBuilder::new();
        self.state = TurnPhase::Streaming;
        self.stopped = false;
    }

    /// Flush the renderer's internal markdown buffer to the printer.
    ///
    /// Call this before `Printer::flush_instant()` on interrupt, so any partial
    /// content sitting in the renderer's block buffer gets queued to the
    /// printer and becomes visible before the interrupt menu appears.
    pub fn flush_renderer(&mut self) {
        self.view.flush();
        self.flush_buffered_json();
    }

    /// Flush the renderer at a streaming-cycle boundary the same response
    /// continues across.
    ///
    /// Commits buffered content like [`flush_renderer`], but leaves a separator
    /// owed by reasoning pending: the continuation resends the request with no
    /// persistent content rendered in between, so its first content decides the
    /// gap's shading.
    ///
    /// [`flush_renderer`]: Self::flush_renderer
    pub fn flush_renderer_for_continuation(&mut self) {
        self.view.flush_for_continuation();
    }

    /// Resolve the live tool-call boundary, returning the background the tool's
    /// chrome should be filled with to keep a reasoning region continuous.
    ///
    /// `chrome_visible` is whether the tool's chrome will be rendered (the live
    /// predicate `show && !json && !hidden`).
    /// When visible, the deferred reasoning separator is drained with the
    /// shading the region dictates and the chat renderer transitions into
    /// tool-call mode; the returned background extends the reasoning region
    /// across the tool chrome (`None` when the tool call doesn't continue a
    /// shaded reasoning region).
    /// When not visible the boundary is transparent and leaves the region
    /// intact for the next visible content.
    pub fn enter_tool_call(&mut self, chrome_visible: bool) -> Option<DefaultBackground> {
        self.view.enter_tool_call_region(chrome_visible)
    }

    /// Return `true` if the current turn can be restarted on another model.
    ///
    /// Holds when the turn contains nothing past its opening request: no
    /// committed response, tool call, follow-up request, or uncommitted partial
    /// content.
    pub fn can_restart_turn(&self, stream: &ConversationStream) -> bool {
        if !self.peek_partial_events().is_empty() {
            return false;
        }

        let mut events = stream.iter().rev();
        events
            .next()
            .is_some_and(ConversationEvent::is_chat_request)
            && events.next().is_some_and(ConversationEvent::is_turn_start)
    }

    /// Restart the current turn on `model`.
    ///
    /// Trims the current turn, appends a config delta setting
    /// `assistant.model.id` to `model`, and starts a new turn with the original
    /// request so the turn's config reflects `model` from its first event.
    ///
    /// Returns `false` without modifying `stream` if [`can_restart_turn`] is
    /// `false`.
    ///
    /// [`can_restart_turn`]: Self::can_restart_turn
    #[must_use]
    pub fn restart_turn_on(
        &mut self,
        stream: &mut ConversationStream,
        model: &ModelIdConfig,
    ) -> bool {
        if !self.can_restart_turn(stream) {
            return false;
        }

        let Some(request) = stream.trim_last_turn() else {
            return false;
        };

        let mut delta = PartialAppConfig::empty();
        delta.assistant.model.id = PartialModelIdOrAliasConfig::Id(model.to_partial());
        stream.add_config_delta(delta);

        // Append to `stream` directly instead of calling `self.start_turn`: the
        // request was already emitted in JSON mode and the view's header state
        // is unchanged.
        stream.start_turn(request);

        self.view.set_model_id(Some(model.to_string()));
        self.prepare_retry_continuation();
        true
    }

    /// Wire the view's tool-separator flag to the turn's `ToolRenderer` so
    /// visible assistant content can cancel a separator owed by a tool result.
    pub fn set_tool_separator(&mut self, flag: Arc<AtomicBool>) {
        self.view.set_tool_separator(flag);
    }

    /// Wire the view's drawn-chrome flag to the turn's `ToolRenderer`, so the
    /// content after a tool call that drew nothing is not spaced from it.
    pub fn set_tool_drawn(&mut self, flag: Arc<AtomicBool>) {
        self.view.set_tool_drawn(flag);
    }

    /// End the turn early: commit any partial assistant content to the stream
    /// and transition to `Complete` so the turn loop persists and exits.
    ///
    /// Used by the turn-level interrupt handler when a Ctrl-C lands between
    /// turn phases.
    pub fn complete_early(&mut self, stream: &mut ConversationStream) {
        for response in self.peek_partial_events() {
            self.push_event(stream, response);
        }

        self.stop();
    }

    /// Handle an interrupt action during LLM streaming.
    ///
    /// Transitions the state machine based on the user's choice from the
    /// interrupt menu.
    /// Partial responses and replies are committed here to keep the state
    /// machine self-contained.
    pub fn handle_streaming_interrupt(
        &mut self,
        action: InterruptAction,
        conversation_stream: &mut ConversationStream,
    ) -> TurnPhase {
        match action {
            // Stop and Escalate both end the turn with the partial content
            // committed; escalation additionally makes the shell begin a
            // graceful shutdown.
            InterruptAction::Stop | InterruptAction::Escalate => {
                // Inject partial content before completing
                for response in self.peek_partial_events() {
                    self.push_event(conversation_stream, response);
                }

                self.stop();
            }

            InterruptAction::Abort => self.state = TurnPhase::Aborted,

            InterruptAction::Continue => {
                for response in self.peek_partial_events() {
                    self.push_event(conversation_stream, response);
                }

                self.prepare_continuation();
            }

            InterruptAction::Reply { content, echo } => {
                // Inject partial reasoning + message as assistant events first,
                // before the user's reply, so the resumed model sees its own
                // interrupted reasoning as context.
                for response in self.peek_partial_events() {
                    self.push_event(conversation_stream, response);
                }

                let request = ChatRequest {
                    content,
                    schema: None,
                    resources: vec![],
                    author: self.author.clone(),
                };

                // A reply the terminal never saw goes through the view
                // (labeled user header + body), the same way replay would emit
                // this `ChatRequest`. One that is already in scrollback is
                // skipped — but the assistant-header gate still resets, so the
                // next assistant chunk prints a fresh `── jp …` header.
                if echo {
                    self.view.render_user_request(&request);
                } else {
                    self.view.begin_turn();
                }
                self.push_event(conversation_stream, request);
                self.prepare_continuation();
            }

            // Resume and tool-related actions don't change state during
            // streaming.
            // `PromptFailed` decided nothing at all, so it must not commit
            // partial content or move the phase either; callers filter it out
            // before reaching here.
            InterruptAction::Resume
            | InterruptAction::ToolCancelled { .. }
            | InterruptAction::RestartTool
            | InterruptAction::PromptFailed => {}
        }

        self.state
    }

    /// Handle an interrupt action during tool execution.
    ///
    /// Tool interrupts have different semantics than streaming interrupts:
    ///
    /// - `ToolCancelled`: Cancel tools and continue with cancelled responses
    /// - `RestartTool`: Cancel and restart tool execution
    ///
    /// The actual cancellation is signaled via the `CancellationToken` which
    /// the caller must manage.
    /// This method only handles state transitions.
    /// Currently a no-op reserved for future state transitions.
    /// The shell handles cancellation via [`CancellationToken`] and restart via
    /// [`ToolInterruptResult`].
    ///
    /// [`CancellationToken`]: tokio_util::sync::CancellationToken
    /// [`ToolInterruptResult`]: crate::cmd::query::interrupt::signals::ToolInterruptResult
    #[allow(clippy::unused_self, clippy::match_same_arms)]
    pub fn handle_tool_interrupt(&mut self, action: &InterruptAction) {
        match action {
            InterruptAction::ToolCancelled { .. } | InterruptAction::RestartTool => {}
            _ => {}
        }
    }

    /// Push an event to the stream and emit as JSON if in JSON mode.
    ///
    /// Structured responses and tool calls are buffered until the response
    /// finishes; see `buffered_json`.
    fn push_event(&mut self, stream: &mut ConversationStream, event: impl Into<ConversationEvent>) {
        let event = event.into();
        if self.json_emitter.is_some()
            && (event.is_tool_call_request()
                || event
                    .as_chat_response()
                    .is_some_and(ChatResponse::is_structured))
        {
            self.buffered_json.push(event.clone());
        } else {
            self.emit_json(&event);
        }
        stream
            .current_turn_mut()
            .add_event(event)
            .build()
            .expect("Invalid ConversationStream state");
    }

    /// Emit buffered structured responses for the current response.
    fn flush_buffered_json(&mut self) {
        for event in std::mem::take(&mut self.buffered_json) {
            self.emit_json(&event);
        }
    }

    /// Emit a conversation event as NDJSON if in JSON mode.
    fn emit_json(&self, event: &ConversationEvent) {
        if let Some(emitter) = &self.json_emitter {
            emitter.emit(event);
        }
    }
}

/// Returns `true` if the most recent turn contains any `ToolCallRequest` that
/// lacks a matching `ToolCallResponse` anywhere in the stream.
///
/// Used by the state machine to decide whether to transition into the executing
/// phase.
/// Looking across all turns for responses (rather than just the current turn)
/// is intentional: in correct operation responses always live in the same turn
/// as their request, but the cross-turn check makes the predicate robust
/// against any future code path that might commit responses to a different
/// turn.
fn has_unresponded_tool_calls_in_current_turn(stream: &ConversationStream) -> bool {
    let responded_ids: std::collections::HashSet<&str> = stream
        .iter()
        .filter_map(ConversationEvent::as_tool_call_response)
        .map(|r| r.id.as_str())
        .collect();

    stream.last_turn_events().any(|event| {
        event
            .as_tool_call_request()
            .is_some_and(|r| !responded_ids.contains(r.id.as_str()))
    })
}

/// Whether the model's response to the latest request holds a message,
/// structured output, or a tool call.
///
/// The latest request is the user's [`ChatRequest`] or the most recent tool
/// results.
/// Reasoning alone is not an answer.
fn current_cycle_has_answer(stream: &ConversationStream) -> bool {
    stream
        .iter()
        .rev()
        .take_while(|e| !e.is_chat_request() && !e.is_tool_call_response())
        .any(|e| {
            e.is_tool_call_request() || e.as_chat_response().is_some_and(|r| !r.is_reasoning())
        })
}

/// Build the chrome notice for a stream that ended on a non-standard finish
/// reason, or `None` for a clean completion.
///
/// `dropped_tools` names any tool calls discarded because the stream stopped
/// mid-call (typically a max-tokens truncation).
/// Returns `None` for [`FinishReason::Completed`] and the internal
/// [`FinishReason::Retry`] signal.
fn finish_notice(reason: &FinishReason, dropped_tools: &[String]) -> Option<String> {
    match reason {
        FinishReason::Completed | FinishReason::Retry => None,
        FinishReason::MaxTokens => Some(match dropped_tools {
            [] => "Response truncated: reached the model's max output tokens. Raise `max_tokens` \
                   or narrow the request."
                .to_string(),
            [name] => format!(
                "Response truncated while building the `{name}` tool call: reached the model's \
                 max output tokens. Raise `max_tokens` or narrow the request."
            ),
            names => format!(
                "Response truncated while building tool calls ({}): reached the model's max \
                 output tokens. Raise `max_tokens` or narrow the request.",
                names.join(", ")
            ),
        }),
        FinishReason::Refused {
            category,
            explanation,
        } => {
            let category = category
                .as_deref()
                .map_or_else(String::new, |c| format!(" ({c})"));
            let explanation = explanation
                .as_deref()
                .map_or_else(String::new, |e| format!(": {}", e.trim_end_matches('.')));
            Some(format!(
                "The model declined this request{category}{explanation}. Reword the request, or \
                 retry it on another model with `--model`."
            ))
        }
        FinishReason::SchemaMismatch => {
            Some("The model's response did not match its schema and was discarded.".to_owned())
        }
        FinishReason::Other(value) => {
            let detail = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            Some(format!("Model stopped early ({detail})."))
        }
    }
}

/// Emits [`ConversationEvent`]s as NDJSON lines via the printer.
struct JsonEmitter {
    printer: Arc<Printer>,
}

impl JsonEmitter {
    fn emit(&self, event: &ConversationEvent) {
        let Ok(json) = serde_json::to_value(event) else {
            warn!("Failed to serialize event to JSON, skipping.");
            return;
        };
        let line = if self.printer.format().is_json_pretty() {
            serde_json::to_string_pretty(&json)
        } else {
            serde_json::to_string(&json)
        }
        .unwrap_or_else(|_| json.to_string());

        self.printer.println_raw(&line);
    }
}

#[cfg(test)]
#[path = "coordinator_tests.rs"]
mod tests;
