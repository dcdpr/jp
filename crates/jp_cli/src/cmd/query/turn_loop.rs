//! Extracted turn loop for testability.
//!
//! This module contains the core turn loop logic, extracted from `handle_turn`
//! to enable integration testing with mock providers.

use std::{
    collections::{BTreeMap, VecDeque},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use camino::Utf8Path;
use futures::{
    Stream, StreamExt as _, future,
    stream::{self, SelectAll},
};
use indexmap::IndexMap;
use jp_config::{
    AppConfig, PartialConfig, ToPartial as _,
    assistant::{request::MaxResponseBytes, tool_choice::ToolChoice},
    conversation::{InquiryOnError, tool::QuestionTarget},
    model::id::{ModelIdConfig, ProviderId},
    style::streaming::StreamingConfig,
};
use jp_conversation::{
    ConversationStream,
    event::{ChatRequest, ToolCallResponse},
};
use jp_inquire::prompt::PromptBackend;
use jp_llm::{
    DynProvider, Error as LlmError, EventStream,
    error::{StreamError, StreamErrorKind},
    event::{Event, EventPart, FinishReason, NoticeSink, ToolCallPart},
    model::ModelDetails,
    provider::get_provider,
    query::{ChatQuery, QueryContext, ToolExecution, Truncation},
    with_idle_timeout, with_output_limit,
};
use jp_printer::{ErrChannel, Printer, RegionStyle, StatusRegion};
use jp_tool::{InvocationContext, ToolDefinition};
use jp_workspace::{ConversationLock, ConversationMut};
use tokio_stream::wrappers::ReceiverStream;
use tracing::{debug, info, warn};

use super::{
    PendingStreamTrim,
    draft::ReplyDraft,
    interrupt::{
        InterruptAction, LoopAction, StreamingInterruptResult, TurnInterrupts,
        apply_streaming_interrupt, handle_llm_event, handle_streaming_interrupt, reply_edit_mode,
        signals::InterruptUi,
    },
    stream::{
        ResponseBoundary, StreamErrorOutcome, StreamRetryState, agent_restart_is_safe,
        commit_partial_response, handle_stream_error,
    },
    thread::{build_sections, build_thread},
    tool::{
        Host, PendingTools, ToolCallState, ToolCoordinator, ToolEvent, ToolPrompter, ToolRenderer,
        build_execution_plan,
        executor::Review,
        inquiry::{
            DynInquiryBackend, InquiryConfig, InquiryFallback, InquiryModel, LlmInquiryBackend,
            SharedError,
        },
        unresponded_requests,
    },
    turn::{Action, CommittedEvent, TurnCoordinator, TurnEnding, TurnPhase, TurnState},
};
use crate::{
    cmd::{
        self,
        query::tool::coordinator::{ExecutionOutcome, ExecutionResult},
    },
    editor::build_editor_backend,
    error::Error,
    output::background_notice_sink,
    render::metadata::set_rendered_arguments,
    signals::{InterruptNotice, SignalRouter, TurnInterrupt},
};

/// Events produced by the merged streaming loop sources.
enum StreamingLoopEvent {
    /// A Ctrl-C press delivered by the signal router, carried as the notice the
    /// loop resolves once it has decided what the press did.
    Interrupt(InterruptNotice),
    /// An interrupt from a client driving this turn from outside the process,
    /// which arrives already decided because there was no menu to show.
    ClientInterrupt(InterruptAction),
    /// An event from the LLM provider stream.
    Llm(Box<Result<Event, StreamError>>),
    /// Something a tool call's work in flight reported back.
    Tool(Box<ToolEvent>),
}

impl StreamingLoopEvent {
    /// Whether handling this needs the terminal to itself: the interrupt menu,
    /// or a stream error's retry notice and menu.
    ///
    /// While a tool call's prompt is open these wait until it closes, rather
    /// than draw over it.
    fn needs_terminal(&self) -> bool {
        match self {
            Self::Interrupt(_) => true,
            Self::Llm(result) => result.is_err(),
            // Nothing here draws: a client interrupt arrives already decided.
            Self::ClientInterrupt(_) | Self::Tool(_) => false,
        }
    }
}

/// Wrapper enum that unifies heterogeneous stream sources for [`SelectAll`].
///
/// Each variant holds a different concrete stream type, but they all yield
/// [`StreamingLoopEvent`].
/// This avoids boxing while allowing `select_all` to poll them as a single
/// merged stream.
enum StreamSource<S, L> {
    Interrupt(S),
    Llm(L),
}

impl<S, L> Stream for StreamSource<S, L>
where
    S: Stream<Item = StreamingLoopEvent> + Unpin,
    L: Stream<Item = StreamingLoopEvent> + Unpin,
{
    type Item = StreamingLoopEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.get_mut() {
            Self::Interrupt(s) => Pin::new(s).poll_next(cx),
            Self::Llm(s) => Pin::new(s).poll_next(cx),
        }
    }
}

/// Claim the status region that shows how long the provider has been silent.
///
/// The row reads `⏱ Waiting… 4.2s (sending request)`, appearing once
/// `style.streaming.progress.delay_secs` has passed and ticking until the
/// region is released.
/// Returns an inert region when `style.streaming.progress.show` is off, or when
/// the terminal cannot carry one: a non-pretty format, JSON output, or a stderr
/// that is not a terminal.
fn claim_waiting_region(printer: &Printer, config: &StreamingConfig) -> StatusRegion {
    if !config.progress.show {
        return StatusRegion::inert();
    }

    printer.status_region(RegionStyle::new(
        Duration::from_secs(u64::from(config.progress.delay_secs)),
        Duration::from_millis(u64::from(config.progress.interval_ms)),
        |secs, detail| match detail {
            Some(detail) => format!("⏱ Waiting… {secs:.1}s ({detail})"),
            None => format!("⏱ Waiting… {secs:.1}s"),
        },
    ))
}

/// Whether a streaming-loop event leaves the waiting indicator running.
///
/// Keep-alive pings, history patches, and part-less flushes produce no terminal
/// output, so the indicator stays up through them.
/// Everything else (content parts, finish, stream errors, signals, preparing
/// ticks) is about to write to the terminal and releases the indicator first.
///
/// A `Flush` that commits content is always preceded by a `Part` for the same
/// index, which already released the indicator; only a part-less flush, which
/// commits nothing, can reach a live indicator.
fn event_keeps_waiting_indicator(event: &StreamingLoopEvent) -> bool {
    match event {
        StreamingLoopEvent::Llm(result) => matches!(
            result.as_ref(),
            Ok(Event::KeepAlive | Event::ResponseStart | Event::Patch(_) | Event::Flush { .. })
        ),
        StreamingLoopEvent::Interrupt(_)
        | StreamingLoopEvent::ClientInterrupt(_)
        | StreamingLoopEvent::Tool(_) => false,
    }
}

/// Runs the turn loop: streaming from LLM, handling signals, executing tools.
///
/// This is extracted from `handle_turn` to enable integration testing without
/// requiring a real LLM provider.
/// The function handles the complete turn lifecycle:
///
/// 1. Streaming LLM responses
/// 2. Handling user interrupts (Ctrl+C)
/// 3. Executing tool calls
/// 4. Persisting conversation state
///
/// Returns how the turn ended ([`TurnEnding`]).
///
/// A reply the user backs out of with `Esc` is saved to `reply_draft`.
///
/// # Errors
///
/// Returns an error if:
///
/// - LLM streaming fails with a non-retryable error
/// - Tool execution fails critically
/// - Workspace persistence fails
#[expect(clippy::too_many_arguments)]
pub(super) async fn run_turn_loop(
    provider: Arc<dyn DynProvider>,
    model: &ModelDetails,
    cfg: &AppConfig,
    signals: &SignalRouter,
    root: &Utf8Path,
    invocation: InvocationContext,
    interactive: bool,
    lock: &ConversationLock,
    tool_choice: ToolChoice,
    tools: &[ToolDefinition],
    printer: Arc<Printer>,
    prompt_backend: Arc<dyn PromptBackend>,
    mut tool_coordinator: ToolCoordinator,
    chat_request: ChatRequest,
    pending_trim: PendingStreamTrim,
    turn_interrupt: TurnInterrupt,
    interrupts: TurnInterrupts,
    reply_draft: ReplyDraft,
) -> Result<TurnEnding, Error> {
    let result = drive_turn(
        provider,
        model,
        cfg,
        signals,
        root,
        invocation,
        interactive,
        lock,
        tool_choice,
        tools,
        printer,
        prompt_backend,
        &mut tool_coordinator,
        chat_request,
        pending_trim,
        turn_interrupt,
        interrupts,
        reply_draft,
    )
    .await;

    // However the turn ended, a question a call still had open is recorded as
    // withdrawn. Left unanswered, the next load would drop it as unpaired, and
    // the conversation would lose the record that it was asked.
    tool_coordinator.abandon(&lock.as_mut());
    result
}

/// The body of [`run_turn_loop`], which settles the coordinator's open
/// questions once this returns.
#[expect(clippy::too_many_lines, clippy::too_many_arguments)]
async fn drive_turn(
    provider: Arc<dyn DynProvider>,
    model: &ModelDetails,
    cfg: &AppConfig,
    signals: &SignalRouter,
    root: &Utf8Path,
    invocation: InvocationContext,
    interactive: bool,
    lock: &ConversationLock,
    mut tool_choice: ToolChoice,
    tools: &[ToolDefinition],
    printer: Arc<Printer>,
    prompt_backend: Arc<dyn PromptBackend>,
    tool_coordinator: &mut ToolCoordinator,
    chat_request: ChatRequest,
    pending_trim: PendingStreamTrim,
    mut turn_interrupt: TurnInterrupt,
    mut interrupts: TurnInterrupts,
    reply_draft: ReplyDraft,
) -> Result<TurnEnding, Error> {
    // The turn-level interrupt handler (RFD 045) is the outermost handler scope
    // within the turn: it owns the gaps between phases (persistence, thread
    // building, response processing) and receives interrupts the inner
    // streaming/tool handlers decline. Its notifications are consumed at the top
    // of each phase-loop iteration.
    //
    // Handed in rather than registered here, because the same handler covers the
    // spans before the turn: an interrupt arriving while MCP servers start or
    // the model is looked up has to reach the receiver this loop goes on to
    // read, not one that was dropped on the way.

    // Owned copy so interactive model fallback can replace the active model
    // mid-turn.
    let mut model = model.clone();

    let mut turn_state = TurnState::default();
    let mut stream_retry = StreamRetryState::new(cfg.assistant.request);
    let output_limit = cfg.assistant.request.max_response_bytes.bytes();
    let mut turn_coordinator = TurnCoordinator::new(
        printer.clone(),
        cfg.style.clone(),
        cfg.user.name.clone(),
        cfg.assistant.name.clone(),
        Some(cfg.assistant.model.id.resolved()?.to_string()),
    );
    let query_invocation = invocation;
    let mut tool_renderer = ToolRenderer::new(
        ErrChannel::new(if cfg.style.tool_call.show && !printer.format().is_json() {
            printer.clone()
        } else {
            Printer::sink().into()
        }),
        cfg.style.clone(),
    );
    // Share the owed-separator flag so visible assistant content rendered by
    // the coordinator can cancel a blank line owed by a preceding tool result.
    turn_coordinator.set_tool_separator(tool_renderer.separator_flag());
    turn_coordinator.set_tool_drawn(tool_renderer.drawn_flag());

    let mut inquiry_backend: Arc<dyn DynInquiryBackend> = build_inquiry_backend(
        cfg,
        tools.to_vec(),
        model.clone(),
        provider.clone(),
        background_notice_sink("inquiry"),
    )?;

    info!(model = model.name(), "Starting conversation turn.");

    // Set when an executing phase aborts via user-initiated restart.
    // The next executing phase walks the stream for unresponded requests
    // and re-prepares them.
    let mut restart_requested = false;

    let mut continuation: Option<EventStream> = None;
    let mut execution = ToolExecution::Caller;

    // Prompter shared between streaming (permission prompts) and
    // executing (tool question prompts) phases.
    let prompter = Arc::new(ToolPrompter::with_prompt_backend(
        printer.clone(),
        build_editor_backend(&cfg.editor, &printer),
        prompt_backend.clone(),
        reply_edit_mode(cfg.editor.inline.edit_mode),
    ));

    loop {
        // A Ctrl-C that landed between phases ends the turn gracefully:
        // commit any partial assistant content and complete.
        if let Some(notice) = turn_interrupt.try_recv() {
            info!("Interrupt received between turn phases; completing the turn.");
            lock.as_mut()
                .update_events(|stream| turn_coordinator.complete_early(stream));
            notice.handled();
        }

        // A client's interrupt that landed between phases is applied the same
        // way the streaming loop applies one: a stop completes the turn, a
        // reply becomes the next request.
        //
        // One per iteration, because applying one can end the turn, and
        // whatever followed it was aimed at a turn that no longer exists.
        if let Some(action) = client_interrupt_between_phases(
            turn_coordinator.current_phase(),
            continuation.is_some(),
            &mut interrupts,
        ) {
            info!(?action, "Client interrupt received between turn phases.");
            let result = lock.as_mut().update_events(|stream| {
                apply_streaming_interrupt(action, &mut turn_coordinator, stream)
            });

            if result == StreamingInterruptResult::Abort {
                return Ok(TurnEnding::Aborted);
            }
        }

        match turn_coordinator.current_phase() {
            TurnPhase::Idle => {
                // The turn-start commit point: any replay trim deferred while
                // building the request (see [`PendingStreamTrim`]) is applied
                // in the same `update_events` scope that appends the new
                // request, so the durable stream never persists the removal
                // without its replacement.
                lock.as_mut().update_events(|stream| {
                    pending_trim.apply(stream);
                    turn_coordinator.start_turn(stream, chat_request.clone());
                });
            }

            TurnPhase::Complete | TurnPhase::Aborted => return Ok(turn_coordinator.ending()),

            TurnPhase::Streaming => {
                // Calls from a response that failed mid-stream are answered by
                // the synthetic responses below, and requested again by the
                // next one if the assistant still wants them. Their open
                // questions are withdrawn first, so the sanitize below has a
                // pair to keep rather than an orphan to drop.
                tool_coordinator.abandon(&lock.as_mut());

                // Restore structural invariants before each provider request.
                // Specifically: any `ToolCallRequest` without a matching
                // `ToolCallResponse` gets a synthetic error response. Without
                // this, providers like Anthropic reject the request with
                // `tool_use ids were found without tool_result blocks`. The
                // top-level `query.rs` sanitize covers the first cycle; this
                // call covers every subsequent cycle within the turn so a
                // mid-turn corruption never reaches the wire.
                lock.as_mut().update_events(ConversationStream::sanitize);

                // Rebuild thread from workspace events to ensure latest context.
                let events_stream = lock.events().clone();

                let thread = build_thread(events_stream, &cfg.assistant)?;

                let query = ChatQuery {
                    thread,
                    tools: tools.to_vec(),
                    tool_choice: tool_choice.clone(),
                    // Nothing fits the stream to the window on this path, so a
                    // conversation that outgrows it stays answerable only if
                    // the provider is allowed to drop what it cannot hold.
                    truncation: Truncation::Allowed,
                };

                // Claim the waiting region BEFORE the HTTP request. Dropping
                // the handle erases the row if we exit early (error from the
                // provider call, break, return).
                let mut waiting = claim_waiting_region(&printer, &cfg.style.streaming);
                waiting.set_detail("sending request");

                // Waiting-indicator detail shown on non-rendering events (such as
                // keep-alive pings). Before the first text chunk, a ping means
                // response data is arriving; after the first text chunk, it means
                // only that the connection is alive while waiting for more tokens.
                let mut idle_detail = "receiving response data";

                // Build the three event sources for the streaming loop.
                //
                // The interrupt handler registers before the provider request
                // goes out, so a Ctrl-C pressed while the connection is being
                // set up is delivered as soon as the loop starts polling. The
                // guard deregisters the handler when the cycle ends.
                let (interrupt_guard, interrupt_rx) = signals.push_handler();
                let interrupt_stream = StreamSource::Interrupt(
                    ReceiverStream::new(interrupt_rx).map(StreamingLoopEvent::Interrupt),
                );

                let fresh_request = continuation.is_none();
                let mut raw_stream = if let Some(stream) = continuation.take() {
                    stream
                } else {
                    stream_retry.start_attempt();
                    let started = match provider
                        .start_query(&model, query, QueryContext {
                            root: root.to_path_buf(),
                            mcp_endpoint: tool_coordinator.endpoint(),
                            invocation: Some(query_invocation.clone()),
                        })
                        .await
                    {
                        Ok(started) => started,
                        Err(error) => {
                            return Err(with_served_models(
                                error.into(),
                                provider.as_ref(),
                                &model,
                            )
                            .await);
                        }
                    };
                    execution = started.execution;
                    tool_coordinator
                        .set_execution(execution)
                        .map_err(Error::McpHost)?;
                    // Update per request: a credential switch mid-turn can
                    // move the turn to a route with a different ceiling.
                    tool_coordinator.set_response_ceiling(started.tool_response_ceiling);
                    let raw_stream = started.events;
                    let raw_stream = match stream_retry.idle_timeout() {
                        Some(idle) => with_idle_timeout(raw_stream, idle),
                        None => raw_stream,
                    };
                    // Wrapped outside the provider stream, so the bytes of every
                    // chained continuation accumulate against a single ceiling
                    // rather than resetting per link. Bytes the provider discards
                    // while merging those links are billed but never seen here.
                    match output_limit {
                        Some(max) => with_output_limit(raw_stream, max),
                        None => raw_stream,
                    }
                };
                waiting.set_detail("waiting for first tokens");
                let llm_stream = StreamSource::Llm(
                    (&mut raw_stream)
                        .fuse()
                        .map(|result| StreamingLoopEvent::Llm(Box::new(result)))
                        // Backstop: if the provider stream ends without a
                        // terminal `Finished` event (a dropped or stalled
                        // connection), the loop would otherwise pend forever:
                        // `SelectAll` only completes once the signal and tick
                        // sources are also exhausted, and those never end.
                        // Append a synthetic transient error so a premature end
                        // routes through the same retry path as any other
                        // stream failure. A normal `Finished` breaks the loop
                        // before this sentinel is ever polled.
                        .chain(stream::once(future::ready(StreamingLoopEvent::Llm(
                            Box::new(Err(StreamError::transient(
                                "provider stream ended without a terminal event",
                            ))),
                        )))),
                );
                if fresh_request {
                    turn_state.request_count += 1;
                }

                // Reset preparing display for this streaming cycle.
                tool_renderer.reset();

                // Whether we've seen at least one provider event this cycle,
                // used to reset the retry budget on the first successful
                // event.
                let mut received_provider_event = false;

                let mut streams: SelectAll<_> =
                    SelectAll::from_iter([interrupt_stream, llm_stream]);

                let mut conv = lock.as_mut();

                // Events that need the terminal to themselves, held while a tool
                // call's prompt owns it.
                let mut held: VecDeque<StreamingLoopEvent> = VecDeque::new();

                loop {
                    // A tool call's prompt does not stop the stream: text and
                    // later calls keep arriving, and the printer holds what they
                    // write until the prompt closes. Only what would draw over the
                    // prompt waits for it.
                    let event = if !tool_coordinator.prompt_active()
                        && let Some(event) = held.pop_front()
                    {
                        event
                    } else {
                        let event = tokio::select! {
                            event = streams.next() => match event {
                                Some(event) => event,
                                None => break,
                            },
                            event = tool_coordinator.next_event() => {
                                StreamingLoopEvent::Tool(Box::new(event))
                            }
                            // Polled alongside the provider stream so a
                            // client's interrupt lands while the turn is
                            // streaming, rather than waiting for the phase to
                            // end on its own.
                            Some(action) = interrupts.next() => {
                                StreamingLoopEvent::ClientInterrupt(action)
                            }
                        };
                        if tool_coordinator.prompt_active() && event.needs_terminal() {
                            held.push_back(event);
                            continue;
                        }
                        event
                    };

                    // The indicator survives events that render nothing and is
                    // released on the first event that can write to the
                    // terminal. The printer erases the row before that write
                    // lands, so no ordering is owed here.
                    if event_keeps_waiting_indicator(&event) {
                        waiting.set_detail(idle_detail);
                    } else {
                        waiting.release();
                    }

                    match event {
                        StreamingLoopEvent::Tool(event) => {
                            let mut host = Host {
                                prompter: &prompter,
                                inquiry_backend: &inquiry_backend,
                                conv: &mut conv,
                                turn_state: &mut turn_state,
                                renderer: &mut tool_renderer,
                                printer: &printer,
                                interactive,
                            };
                            tool_coordinator.handle(*event, &mut host);
                        }

                        StreamingLoopEvent::Interrupt(notice) => {
                            let llm_alive =
                                streams.iter().any(|s| matches!(s, StreamSource::Llm(_)));

                            let action = conv.update_events(|stream| {
                                handle_streaming_interrupt(
                                    &mut turn_coordinator,
                                    stream,
                                    &printer,
                                    prompt_backend.as_ref(),
                                    build_editor_backend(&cfg.editor, &printer),
                                    reply_edit_mode(cfg.editor.inline.edit_mode),
                                    reply_draft.clone(),
                                    &cfg.interrupt.streaming,
                                    !llm_alive,
                                )
                            });

                            // The menu answered the press, so it no longer
                            // counts toward the router's escalation ladder: the
                            // next one opens this menu again instead of
                            // bypassing it. An escalation is the user asking to
                            // get past the menu, and a menu that could not run
                            // answered nothing; both leave the press in place so
                            // the ladder still gets the user out.
                            match action {
                                StreamingInterruptResult::Escalate
                                | StreamingInterruptResult::PromptFailed => {}
                                _ => notice.handled(),
                            }

                            match action {
                                // Either the user chose to keep waiting, or the
                                // menu could not be shown and nothing happened.
                                StreamingInterruptResult::Continue
                                | StreamingInterruptResult::PromptFailed => {}
                                StreamingInterruptResult::Break => break,
                                StreamingInterruptResult::Abort => return Ok(TurnEnding::Aborted),
                                // The menu itself was cancelled with Ctrl-C:
                                // partial content is committed and the turn is
                                // complete; begin a graceful shutdown and end
                                // the turn with the interrupt error.
                                StreamingInterruptResult::Escalate => {
                                    signals.shutdown_token().cancel();
                                    return Err(cmd::Error::interrupted().into());
                                }
                            }
                        }

                        StreamingLoopEvent::ClientInterrupt(action) => {
                            // Nothing is about to prompt, but the partial
                            // content this commits has to reach the terminal in
                            // the order it was produced, which is what the menu
                            // path flushes for too.
                            turn_coordinator.flush_renderer();
                            printer.flush_instant();

                            info!(?action, "Client interrupt received during streaming.");

                            let result = conv.update_events(|stream| {
                                apply_streaming_interrupt(action, &mut turn_coordinator, stream)
                            });

                            match result {
                                StreamingInterruptResult::Continue
                                | StreamingInterruptResult::PromptFailed => {}
                                StreamingInterruptResult::Break => break,
                                StreamingInterruptResult::Abort => return Ok(TurnEnding::Aborted),
                                StreamingInterruptResult::Escalate => {
                                    signals.shutdown_token().cancel();
                                    return Err(cmd::Error::interrupted().into());
                                }
                            }
                        }

                        StreamingLoopEvent::Llm(event) => {
                            let event = *event;

                            // Stream errors are handled by the unified retry
                            // logic, the single source of truth for retries.
                            let event = match event {
                                Ok(event) => event,
                                Err(e) => {
                                    tool_renderer.cancel_all();
                                    // Retryable or not, an agent stream with a
                                    // call of unknown outcome ends the turn:
                                    // restarting it could run that call twice.
                                    if matches!(execution, ToolExecution::Agent { .. })
                                        && !agent_restart_is_safe(&conv.events())
                                    {
                                        commit_partial_response(
                                            &mut turn_coordinator,
                                            &conv,
                                            &printer,
                                            ResponseBoundary::Final,
                                        );
                                        conv.flush()?;
                                        return Err(with_served_models(
                                            LlmError::Stream(e).into(),
                                            provider.as_ref(),
                                            &model,
                                        )
                                        .await);
                                    }

                                    // `UnknownModel` is non-retryable; in
                                    // interactive mode, prompt the user to pick
                                    // an available model and restart the turn if
                                    // no response content has been emitted yet.
                                    if interactive
                                        && e.kind == StreamErrorKind::UnknownModel
                                        && turn_coordinator.can_restart_turn(&conv.events())
                                        && let Some(picked) = pick_served_model(
                                            provider.as_ref(),
                                            &model,
                                            prompt_backend.as_ref(),
                                            &printer,
                                        )
                                        .await
                                        && conv.update_events(|stream| {
                                            turn_coordinator.restart_turn_on(stream, &picked.id)
                                        })
                                    {
                                        info!(
                                            from = %model.id,
                                            to = %picked.id,
                                            "Restarted the turn on a model the provider serves."
                                        );

                                        model = picked;
                                        inquiry_backend = build_inquiry_backend(
                                            cfg,
                                            tools.to_vec(),
                                            model.clone(),
                                            provider.clone(),
                                            background_notice_sink("inquiry"),
                                        )?;

                                        break;
                                    }

                                    match handle_stream_error(
                                        e,
                                        &mut stream_retry,
                                        &mut turn_coordinator,
                                        &conv,
                                        &printer,
                                        signals,
                                        &mut interrupts,
                                    )
                                    .await
                                    {
                                        StreamErrorOutcome::Retry => break,

                                        StreamErrorOutcome::Fatal(error) => {
                                            // Persist any partial content
                                            // flushed before aborting, so a
                                            // fatal stream error doesn't
                                            // discard streamed work.
                                            if let Err(err) = conv.flush() {
                                                warn!("Failed to persist before abort: {err}");
                                            }
                                            return Err(with_served_models(
                                                error,
                                                provider.as_ref(),
                                                &model,
                                            )
                                            .await);
                                        }
                                        // A Ctrl-C cut the backoff wait short:
                                        // run the streaming interrupt flow with
                                        // the stream known dead.
                                        StreamErrorOutcome::Interrupted(notice) => {
                                            let action = conv.update_events(|stream| {
                                                handle_streaming_interrupt(
                                                    &mut turn_coordinator,
                                                    stream,
                                                    &printer,
                                                    prompt_backend.as_ref(),
                                                    build_editor_backend(&cfg.editor, &printer),
                                                    reply_edit_mode(cfg.editor.inline.edit_mode),
                                                    reply_draft.clone(),
                                                    &cfg.interrupt.streaming,
                                                    true,
                                                )
                                            });

                                            match action {
                                                StreamingInterruptResult::Escalate
                                                | StreamingInterruptResult::PromptFailed => {}
                                                _ => notice.handled(),
                                            }

                                            match action {
                                                // With a dead stream, "continue"
                                                // commits partial output as
                                                // continuation context and breaks
                                                // for a fresh request; a
                                                // keep-polling Continue cannot
                                                // occur here.
                                                // A menu that could not run also
                                                // breaks: the stream is dead, so
                                                // there is nothing to resume.
                                                StreamingInterruptResult::Continue
                                                | StreamingInterruptResult::PromptFailed
                                                | StreamingInterruptResult::Break => break,
                                                StreamingInterruptResult::Abort => {
                                                    return Ok(TurnEnding::Aborted);
                                                }
                                                StreamingInterruptResult::Escalate => {
                                                    signals.shutdown_token().cancel();
                                                    return Err(cmd::Error::interrupted().into());
                                                }
                                            }
                                        }
                                        // The partial response was already
                                        // committed before the backoff wait, so
                                        // `apply_streaming_interrupt` only
                                        // records the interrupt action (e.g.
                                        // appending a reply or completing the
                                        // turn).
                                        StreamErrorOutcome::ClientInterrupt(action) => {
                                            // `commit_partial_response` flushed
                                            // with `ResponseBoundary::Continuation`,
                                            // leaving any open reasoning region
                                            // pending for the retry; close it
                                            // before applying the interrupt.
                                            turn_coordinator.flush_renderer();
                                            printer.flush_instant();

                                            info!(
                                                ?action,
                                                "Client interrupt received during retry backoff."
                                            );

                                            let result = conv.update_events(|stream| {
                                                apply_streaming_interrupt(
                                                    action,
                                                    &mut turn_coordinator,
                                                    stream,
                                                )
                                            });

                                            match result {
                                                // The stream has already ended,
                                                // so there is nothing left to
                                                // poll; break to start a fresh
                                                // request.
                                                StreamingInterruptResult::Continue
                                                | StreamingInterruptResult::PromptFailed
                                                | StreamingInterruptResult::Break => break,
                                                StreamingInterruptResult::Abort => {
                                                    return Ok(TurnEnding::Aborted);
                                                }
                                                StreamingInterruptResult::Escalate => {
                                                    signals.shutdown_token().cancel();
                                                    return Err(cmd::Error::interrupted().into());
                                                }
                                            }
                                        }
                                    }
                                }
                            };

                            // Reset the retry counters on the first successful
                            // event in this cycle. This ensures that partially
                            // successful streams (rate-limited mid-response)
                            // don't permanently consume the retry budget.
                            //
                            // Only a content part or a non-repair terminal event
                            // counts. A repair cycle is made of patches,
                            // keep-alives, part-less flushes and the rebuild
                            // request itself; counting any of them clears the
                            // rebuild budget on every rebuilt request, so its cap
                            // could never be reached. `reset` also drops the
                            // pending patch record, which a rebuild request needs
                            // intact to be authorized at all.
                            //
                            // A content-bearing flush is always preceded by a
                            // `Part` for the same index, which already reset, so
                            // excluding `Flush` here loses nothing.
                            let advances_cycle = match &event {
                                Event::Part { .. } => true,
                                Event::Finished(reason) => *reason != FinishReason::Retry,
                                // A notice is chrome: it says nothing about
                                // the provider having produced content.
                                Event::Flush { .. }
                                | Event::Patch(_)
                                | Event::KeepAlive
                                | Event::ResponseStart
                                | Event::ToolCallPending { .. }
                                | Event::ToolCallPendingEnd { .. }
                                | Event::Notice(_) => false,
                            };
                            if !received_provider_event && advances_cycle {
                                received_provider_event = true;
                                stream_retry.reset();
                            }
                            if matches!(
                                &event,
                                Event::Finished(reason) if *reason != FinishReason::Retry
                            ) {
                                stream_retry.accept_response();
                            }

                            // Register preparing tool calls. Flush the markdown
                            // buffer first so buffered text appears before the
                            // "Calling tool" line (fixes Issue 1).
                            if let Event::Part {
                                part: EventPart::ToolCall(ToolCallPart::Start { id, name, .. }),
                                ..
                            }
                            | Event::ToolCallPending { id, name } = &event
                            {
                                // The tool-call boundary is owned here: only the
                                // turn loop holds the per-tool config and
                                // renderer needed to decide whether this tool's
                                // chrome is visible, which decides whether the
                                // reasoning region extends across it.
                                let tool_chrome_visible = cfg.style.tool_call.show
                                    && !printer.format().is_json()
                                    && !tool_coordinator.is_hidden(name);
                                let region = turn_coordinator
                                    .enter_tool_call(tool_chrome_visible)
                                    .filter(|_| tool_coordinator.joins_reasoning(name));
                                tool_renderer.set_region(id, region);

                                tool_renderer.register(id, name);
                                tool_coordinator
                                    .set_tool_state(id, ToolCallState::ReceivingArguments {
                                        name: name.clone(),
                                    });
                            }

                            if let Event::ToolCallPendingEnd { id } = &event {
                                tool_renderer.complete(id);
                                tool_coordinator.discard_pending_tool(id);
                            }

                            let is_finished = matches!(event, Event::Finished(_));
                            let is_text = matches!(event, Event::Part {
                                part: EventPart::Message(_) | EventPart::Reasoning(_),
                                ..
                            });

                            // A refusal revokes assistant content the flush below
                            // already wrote: the turn coordinator pops the trailing
                            // chat responses, per `FinishReason::Refused`. Flushing
                            // on that event keeps the removal with the event that
                            // caused it, rather than leaving disk to a later flush
                            // on whichever path the loop takes out of here.
                            let revokes_content =
                                matches!(event, Event::Finished(FinishReason::Refused { .. }));

                            // `handle_llm_event` returns turn control plus
                            // any newly committed event that needs immediate
                            // shell handling. We dispatch on the committed
                            // event, not on the stream tail: a duplicate flush
                            // from a misbehaving provider commits nothing and
                            // so cannot drive a double dispatch.
                            let (action, committed) = conv.update_events(|stream| {
                                handle_llm_event(
                                    event,
                                    &mut turn_coordinator,
                                    stream,
                                    &mut stream_retry,
                                )
                            });

                            // Persist each completed block and each tool call as it
                            // lands, rather than once the phase ends.
                            //
                            // Durability is one reason: a process that dies mid-turn
                            // keeps everything the assistant had finished saying,
                            // instead of losing the whole phase. The other is that
                            // anything reading the conversation from outside this
                            // process sees the turn progress, which is what lets a
                            // second frontend watch a turn rather than only its
                            // result.
                            //
                            // Gated on what was committed rather than on the event:
                            // a flush for an index that buffered nothing, or for a
                            // whitespace-only message, commits nothing, and writing
                            // the whole conversation to record no change is pure
                            // cost on a long one.
                            //
                            // A failed write is not fatal: the phase-end flush will
                            // try again, and the in-memory stream is still correct.
                            //
                            // Content written here is not final: a refusal takes it
                            // back, and the flush on that event is what removes it
                            // from disk again. Until the refusal arrives the block
                            // is readable, so a watcher can see content the turn
                            // goes on to withdraw, and a process that dies in that
                            // window keeps it. Closing that needs persisted records
                            // to carry a provisional marker that readers and
                            // recovery both honour, which the format has no way to
                            // say today.
                            if (committed.is_some() || revokes_content)
                                && let Err(error) = conv.flush()
                            {
                                warn!(%error, "Failed to persist mid-turn; will retry.");
                            }

                            // Re-arm the waiting indicator after each text chunk
                            // so a mid-response stall surfaces to the user. Skip
                            // when the reasoning indicator or a formatting
                            // indicator (with an equal or shorter delay) already
                            // covers the wait.
                            if is_text
                                && matches!(action, LoopAction::Continue)
                                && !turn_coordinator.renderer_shows_status(Duration::from_secs(
                                    u64::from(cfg.style.streaming.progress.delay_secs),
                                ))
                            {
                                waiting = claim_waiting_region(&printer, &cfg.style.streaming);
                                idle_detail = "waiting for more tokens";
                                waiting.set_detail(idle_detail);
                            }

                            match action {
                                LoopAction::Continue => {}
                                LoopAction::Break => break,
                                // The repair cannot or should not continue.
                                // Persist what was streamed and surface the dead
                                // end, which the refusal describes.
                                LoopAction::RebuildRefused(refusal) => {
                                    // A repair cycle renders nothing, so no event
                                    // reached the reset above. Retire the notice
                                    // here, or the abort below leaves it on
                                    // screen.
                                    stream_retry.retire_notice();
                                    commit_partial_response(
                                        &mut turn_coordinator,
                                        &conv,
                                        &printer,
                                        ResponseBoundary::Final,
                                    );
                                    if let Err(err) = conv.flush() {
                                        warn!("Failed to persist before abort: {err}");
                                    }

                                    return Err(LlmError::Stream(StreamError::other(
                                        refusal.to_string(),
                                    ))
                                    .into());
                                }
                            }

                            match committed {
                                // On a flushed tool-call request: clear the temp
                                // line and hand the call to the coordinator. It
                                // formats the call and asks what it needs to
                                // right away; its header and approval prompt
                                // follow every call before it, while the stream
                                // carries on.
                                CommittedEvent::ToolCallRequest(req) => {
                                    tool_coordinator.set_tool_state(&req.id, ToolCallState::Queued);
                                    tool_renderer.complete(&req.id);

                                    let mut host = Host {
                                        prompter: &prompter,
                                        inquiry_backend: &inquiry_backend,
                                        conv: &mut conv,
                                        turn_state: &mut turn_state,
                                        renderer: &mut tool_renderer,
                                        printer: &printer,
                                        interactive,
                                    };
                                    tool_coordinator.submit(req, &mut host);
                                }
                                // The recorded request has empty arguments;
                                // reject the call immediately with an error
                                // response instead of submitting it for
                                // execution.
                                CommittedEvent::InvalidToolCall(call) => {
                                    tool_renderer.complete(&call.id);
                                    tool_coordinator.reject(&call);
                                }
                                CommittedEvent::None | CommittedEvent::Content => {}
                            }

                            if is_finished {
                                tool_renderer.cancel_all();
                            }
                        }
                    }
                }

                // What still waits for a prompt to close has nobody to handle it
                // here anymore: an interrupt goes down the handler stack, and a
                // stream error is moot now the stream has ended.
                for event in held {
                    match event {
                        StreamingLoopEvent::Interrupt(notice) => notice.decline(),
                        StreamingLoopEvent::Llm(event) => {
                            if let Err(error) = *event {
                                warn!(%error, "Stream error after the stream ended; ignored.");
                            }
                        }
                        StreamingLoopEvent::ClientInterrupt(_) | StreamingLoopEvent::Tool(_) => {}
                    }
                }

                drop(streams);
                if matches!(execution, ToolExecution::Agent { .. })
                    && turn_coordinator.current_phase() == TurnPhase::Executing
                {
                    continuation = Some(raw_stream);
                }

                // Deregister the streaming interrupt handler; from here the
                // router treats Ctrl-C as unhandled again.
                drop(interrupt_guard);

                // Clean up any preparing state on early loop exit.
                tool_renderer.cancel_all();

                conv.flush()?;
            }

            TurnPhase::Executing => {
                let mut conv = lock.as_mut();
                let mut host = Host {
                    prompter: &prompter,
                    inquiry_backend: &inquiry_backend,
                    conv: &mut conv,
                    turn_state: &mut turn_state,
                    renderer: &mut tool_renderer,
                    printer: &printer,
                    interactive,
                };

                // On restart: hand the calls in the current turn that have no
                // response back to the coordinator, which takes them through
                // the same path as calls that just streamed.
                if restart_requested {
                    restart_requested = false;

                    let restart_calls = unresponded_requests(&host.conv.events());
                    if restart_calls.is_empty() {
                        break;
                    }
                    for request in restart_calls {
                        tool_coordinator.set_tool_state(&request.id, ToolCallState::Queued);
                        tool_coordinator.submit(request, &mut host);
                    }
                }

                // The stream is the source of truth for what needs a response.
                if unresponded_requests(&host.conv.events()).is_empty() {
                    break;
                }

                let mut interrupt_ui = InterruptUi {
                    turn_coordinator: &mut turn_coordinator,
                    printer: &printer,
                    backend: prompt_backend.as_ref(),
                    editor: build_editor_backend(&cfg.editor, &printer),
                    edit_mode: reply_edit_mode(cfg.editor.inline.edit_mode),
                    reply_draft: reply_draft.clone(),
                };
                let execution_result = tool_coordinator
                    .finish(&mut host, signals, &mut interrupt_ui, &mut interrupts)
                    .await;

                match execution_result.outcome {
                    // The user cancelled the tool interrupt menu itself: an
                    // escalation (RFD 045). The tools were already cancelled,
                    // so persist their responses, begin a graceful shutdown,
                    // and end the turn with the interrupt error.
                    ExecutionOutcome::Escalated => {
                        signals.shutdown_token().cancel();
                        commit_tool_responses(
                            execution_result,
                            tool_coordinator,
                            &mut turn_coordinator,
                            &mut conv,
                        )
                        .await?;
                        return Err(cmd::Error::interrupted().into());
                    }

                    // The user chose "Stop (cancel & exit)" (or configured
                    // `interrupt.tool_call.action = "stop"`): the tools were
                    // cancelled and their cancellation responses filled in.
                    // Persist the responses so every tool call keeps a
                    // matching response, then end the turn without a
                    // follow-up request.
                    //
                    // A client `Abort` during tool execution also maps to
                    // `ExecutionOutcome::Stopped`: the running tools are
                    // cancelled and their cancellation responses are persisted.
                    ExecutionOutcome::Stopped => {
                        commit_tool_responses(
                            execution_result,
                            tool_coordinator,
                            &mut turn_coordinator,
                            &mut conv,
                        )
                        .await?;
                        return Ok(TurnEnding::Stopped);
                    }

                    // The Host lost its connection to the JP MCP Server, so
                    // nothing more can run this turn. Persist the responses
                    // so every tool call keeps a matching response, then end
                    // the turn with an error instead of asking the assistant
                    // to retry on a connection that is gone.
                    ExecutionOutcome::ConnectionLost => {
                        commit_tool_responses(
                            execution_result,
                            tool_coordinator,
                            &mut turn_coordinator,
                            &mut conv,
                        )
                        .await?;
                        return Err(Error::McpConnectionLost);
                    }

                    // The next loop iteration re-executes the cancelled
                    // batch.
                    ExecutionOutcome::Restart => {
                        restart_requested = true;
                    }

                    ExecutionOutcome::Completed => {
                        if commit_tool_responses(
                            execution_result,
                            tool_coordinator,
                            &mut turn_coordinator,
                            &mut conv,
                        )
                        .await?
                        {
                            tool_choice = ToolChoice::Auto;
                        }
                    }
                }
            }
        }
    }

    Ok(turn_coordinator.ending())
}

/// Take a client's interrupt at the top of the turn loop, where this is a
/// moment it can be acted on.
///
/// Anywhere else it stays queued, unacknowledged, for the phase that owns the
/// moment:
///
/// - Not before the turn has started.
///   A client can reach a turn from the moment it is registered, which is a
///   little before its own request is appended, and a reply applied in that
///   window would sit above the message it answers.
/// - Not before tools run.
///   Their requests have no responses yet, and a reply here would sit between
///   the two and move the phase on, leaving the approved calls to be answered
///   by `sanitize` with an error.
///   The executing phase takes it instead, as the answer each cancelled call
///   gives back.
/// - Not before an agent's stream resumes.
///   The request that stream answers has already been sent, so a reply recorded
///   here would never reach the agent.
///   The streaming loop takes it instead, and breaking out of that loop drops
///   the stream for one rebuilt from the conversation.
fn client_interrupt_between_phases(
    phase: TurnPhase,
    resuming_agent: bool,
    interrupts: &mut TurnInterrupts,
) -> Option<InterruptAction> {
    let takes = match phase {
        TurnPhase::Complete => true,
        TurnPhase::Streaming => !resuming_agent,
        TurnPhase::Idle | TurnPhase::Executing | TurnPhase::Aborted => false,
    };

    if takes { interrupts.try_next() } else { None }
}

/// Build the inquiry backend for a turn.
///
/// Inquiry models other than the turn's main `model` are resolved lazily on
/// first use, and provider initialization errors are deferred until an inquiry
/// targets that provider.
/// Turns with no inquiries never trigger either.
/// `conversation.inquiry.on_error` controls whether unreachable inquiry models
/// fall back to `model` or fail the tool call.
fn build_inquiry_backend(
    cfg: &AppConfig,
    tools: Vec<ToolDefinition>,
    model: ModelDetails,
    provider: Arc<dyn DynProvider>,
    notices: NoticeSink,
) -> Result<Arc<LlmInquiryBackend>, Error> {
    // Every field here is already resolved against the top-level assistant by
    // `AppConfig::from_partial_with_defaults`, so an unset inquiry key carries
    // the assistant's value rather than a placeholder to fall back from.
    let inquiry_cfg = &cfg.conversation.inquiry.assistant;
    let sections = build_sections(inquiry_cfg);
    let default_system_prompt = inquiry_cfg.system_prompt.clone();
    let default_max_response_bytes = inquiry_cfg.request.max_response_bytes.bytes();

    // Carried as a partial so the per-question layer below can inherit from it
    // without a second resolution pass, and so it can be applied to the
    // request's stream as a config delta.
    let default_assistant = inquiry_cfg.to_partial();

    let fallback = match cfg.conversation.inquiry.on_error {
        InquiryOnError::Assistant => Some(InquiryFallback::new(
            Arc::clone(&provider),
            model.clone(),
            cfg.assistant.model.to_partial(),
        )),
        InquiryOnError::Fail => None,
    };

    // Pre-populate the main model so inquiries targeting it skip
    // `model_details` and are recognized as the main model by fallback checks.
    let main_model_id = cfg.assistant.model.id.resolved()?;
    let mut models = InquiryModels::new(main_model_id.clone(), provider, model);

    // Models are matched on their configured IDs rather than on the passed-in
    // details, so a CLI model override on the main request is not mistaken for
    // an inquiry override.
    let inquiry_model_id = inquiry_cfg.model.id.resolved()?;
    if inquiry_model_id != main_model_id {
        info!(model = %inquiry_model_id, "Using dedicated model for inquiries.");
    }
    let default_config = InquiryConfig {
        model: models.get(inquiry_model_id, cfg),
        system_prompt: default_system_prompt,
        sections,
        max_response_bytes: default_max_response_bytes,
        assistant: default_assistant,
    };

    let overrides = build_inquiry_overrides(cfg, &default_config, &mut models)?;

    Ok(Arc::new(
        LlmInquiryBackend::new(default_config, overrides, tools, notices).with_fallback(fallback),
    ))
}

/// Per-turn cache of inquiry models and their providers.
///
/// Questions targeting the same model share one [`InquiryModel`] so
/// `model_details` is fetched at most once per turn.
/// Provider initialization errors are cached and surfaced only when an inquiry
/// uses that provider.
struct InquiryModels {
    models: BTreeMap<ModelIdConfig, InquiryModel>,
    providers: IndexMap<ProviderId, Result<Arc<dyn DynProvider>, SharedError>>,
}

impl InquiryModels {
    /// Create a cache seeded with the turn's main model.
    fn new(id: ModelIdConfig, provider: Arc<dyn DynProvider>, details: ModelDetails) -> Self {
        let main = InquiryModel::known(Arc::clone(&provider), details);

        Self {
            providers: IndexMap::from([(id.provider, Ok(provider))]),
            models: BTreeMap::from([(id, main)]),
        }
    }

    /// Return the cached [`InquiryModel`] for `id`, initializing its provider
    /// on first access.
    fn get(&mut self, id: &ModelIdConfig, cfg: &AppConfig) -> InquiryModel {
        if let Some(model) = self.models.get(id) {
            return model.clone();
        }

        let provider = self
            .providers
            .entry(id.provider)
            .or_insert_with(|| {
                get_provider(id.provider, &cfg.providers.llm)
                    .map(Arc::from)
                    .map_err(|error| Arc::new(error) as SharedError)
            })
            .clone();
        let model = InquiryModel::deferred(provider, id.clone());
        self.models.insert(id.clone(), model.clone());
        model
    }
}

/// Walk active tool configs to build per-question [`InquiryConfig`] overrides
/// from `QuestionTarget::Assistant(config)` entries that have non-empty config.
fn build_inquiry_overrides(
    cfg: &AppConfig,
    default_config: &InquiryConfig,
    models: &mut InquiryModels,
) -> Result<IndexMap<(String, String), InquiryConfig>, Error> {
    let mut overrides = IndexMap::new();

    for (tool_name, tool_cfg) in cfg.conversation.tools.iter() {
        for (question_id, question_cfg) in tool_cfg.questions() {
            let QuestionTarget::Assistant(ref per_q) = question_cfg.target else {
                continue;
            };
            if PartialConfig::is_empty(per_q.as_ref()) {
                continue;
            }

            // Resolve per-question model (if overridden), falling back to
            // the default inquiry config's model.
            let has_model_override = !PartialConfig::is_empty(&per_q.model.id);
            let inq_model = if has_model_override {
                let model_id = per_q
                    .model
                    .id
                    .resolve(&cfg.providers.llm.aliases)
                    .map_err(|e| Error::CliConfig(e.to_string()))?;

                models.get(&model_id, cfg)
            } else {
                default_config.model.clone()
            };

            // System prompt: per-question -> global inquiry -> main.
            let system_prompt = per_q
                .system_prompt
                .as_ref()
                .map(|s| s.to_string())
                .or_else(|| default_config.system_prompt.clone());

            // Output ceiling follows the same order. `default_config` already
            // carries the global-inquiry-or-parent value, so an unset
            // per-question ceiling inherits it.
            let max_response_bytes = per_q
                .request
                .max_response_bytes
                .map_or(default_config.max_response_bytes, MaxResponseBytes::bytes);

            // Everything the provider reads from the stream's config follows
            // the same order, so the per-question partial inherits from the
            // global inquiry one rather than from the bare defaults.
            let assistant = per_q
                .as_ref()
                .clone()
                .inherit_from(default_config.assistant.clone());

            overrides.insert((tool_name.to_owned(), question_id.clone()), InquiryConfig {
                model: inq_model,
                system_prompt,
                sections: default_config.sections.clone(),
                max_response_bytes,
                assistant,
            });
        }
    }

    Ok(overrides)
}

/// Commit what the Host settled on for each tool call to the conversation
/// stream, in the stream's order, and flush to disk.
///
/// Returns `true` if a follow-up LLM cycle is needed (i.e. tool responses were
/// added and the coordinator wants to continue).
async fn commit_tool_responses(
    result: ExecutionResult,
    tool: &mut ToolCoordinator,
    turn: &mut super::turn::TurnCoordinator,
    conv: &mut ConversationMut,
) -> Result<bool, Error> {
    // Persist any rendered custom-argument output of the approved calls into
    // the corresponding ToolCallRequest events.
    flush_rendered_arguments(tool, conv);

    let mut pending = PendingTools::new();
    for (id, review) in result.reviews {
        pending.insert(id, review);
    }
    let plan = build_execution_plan(&conv.events(), &mut pending);
    let (items, orphaned) = plan.into_parts();
    let mut indexed: Vec<(usize, Review)> = items
        .into_iter()
        .map(|item| (item.index, item.review))
        .collect();

    // Orphans: a `ToolCallRequest` in the stream's current turn that never
    // reached the coordinator. Should never happen in correct operation: every
    // flushed request is submitted to it. Synthesize an error response so the
    // conversation stays valid (every request must have a response before the
    // next provider call) and surface the inconsistency.
    for (index, request) in orphaned {
        warn!(
            id = %request.id,
            name = %request.name,
            "ToolCallRequest in stream without a pending entry; synthesizing error response.",
        );
        indexed.push((
            index,
            Review::unchanged(ToolCallResponse {
                id: request.id,
                result: Err("Tool call had no prepared executor (internal inconsistency).".into()),
            }),
        ));
    }

    // The plan index is the call's position in the stream, so sorting by it
    // restores stream order for the persisted responses.
    indexed.sort_by_key(|(index, _)| *index);
    let reviews: Vec<_> = indexed.into_iter().map(|(_, review)| review).collect();

    let responses = reviews
        .iter()
        .map(|review| review.response.clone())
        .collect();
    let action = conv.update_events(|stream| turn.handle_tool_responses(stream, responses));
    conv.flush()?;
    // Only now does each call's MCP response reach its caller: the service
    // holds every result until the conversation has it on disk.
    //
    // The conversation is already written at this point, so a failure here is
    // the Host and the execution service disagreeing about a call that, from
    // the user's side, succeeded. Ending the turn over it would discard work
    // that is on disk and about to be answered.
    if let Err(error) = tool.acknowledge_reviews(reviews).await {
        warn!(%error, "Could not acknowledge a recorded tool response.");
    }

    Ok(matches!(action, Action::SendFollowUp))
}

/// Write a single rendered-arguments entry into event metadata.
fn store_rendered_arguments(stream: &mut ConversationStream, tool_call_id: &str, content: &str) {
    let request = stream.iter_mut().find(|event| {
        event
            .as_tool_call_request()
            .is_some_and(|r| r.id == tool_call_id)
    });
    if let Some(event) = request {
        set_rendered_arguments(event, content);
    }
}

/// Drain accumulated rendered arguments from the coordinator and write them
/// into the corresponding `ToolCallRequest` events in the stream.
fn flush_rendered_arguments(coordinator: &mut ToolCoordinator, conv: &mut ConversationMut) {
    let rendered = coordinator.drain_rendered_arguments();
    if rendered.is_empty() {
        return;
    }
    conv.update_events(|stream| {
        for (tool_call_id, content) in &rendered {
            store_rendered_arguments(stream, tool_call_id, content);
        }
    });
}

/// Prompt the user to select an available model from `provider` to replace
/// `model`.
///
/// Returns `None` if fetching the model list fails, no other models are
/// available, or the user cancels the prompt.
async fn pick_served_model(
    provider: &dyn DynProvider,
    model: &ModelDetails,
    prompt_backend: &dyn PromptBackend,
    printer: &Printer,
) -> Option<ModelDetails> {
    let served = match provider.models().await {
        Ok(served) => served,
        Err(error) => {
            debug!(%error, "Could not list the provider's models.");
            return None;
        }
    };

    let candidates: Vec<ModelDetails> = served
        .into_iter()
        .filter(|served| served.id.name != model.id.name)
        .collect();

    if candidates.is_empty() {
        return None;
    }

    let options = candidates
        .iter()
        .map(|candidate| candidate.id.name.to_string())
        .collect();
    let message = format!(
        "The `{}` provider does not serve `{}`. Continue with:",
        model.id.provider, model.id.name
    );
    let mut writer = printer.prompt_writer();
    let picked = prompt_backend
        .select(&message, options, None, &mut writer)
        .ok()?;

    candidates.into_iter().nth(picked)
}

/// Convert an unknown-model [`LlmError`] into [`Error::UnknownModel`] with the
/// provider's available models.
///
/// Returns other errors unchanged.
/// If fetching the model list fails, `available` is left empty.
async fn with_served_models(
    error: Error,
    provider: &dyn DynProvider,
    model: &ModelDetails,
) -> Error {
    let unknown_model = match &error {
        Error::Llm(LlmError::UnknownModel(_)) => true,
        Error::Llm(LlmError::Stream(error)) => error.kind == StreamErrorKind::UnknownModel,
        _ => false,
    };

    if !unknown_model {
        return error;
    }

    let available = match provider.models().await {
        Ok(models) => models
            .into_iter()
            .map(|model| model.id.name.to_string())
            .collect(),
        Err(error) => {
            debug!(%error, "Could not list the provider's models.");
            vec![]
        }
    };

    Error::UnknownModel {
        model: model.id.name.to_string(),
        available,
    }
}

#[cfg(test)]
mod tests;
