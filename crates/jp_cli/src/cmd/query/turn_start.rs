//! Prepare and start a conversation turn.
//!
//! [`TurnInputs::collect`] loads attachments and admits command plugins from
//! [`Ctx`]; [`TurnInputs::run`] awaits MCP server startup and the model lookup,
//! assembles the [`Thread`], and delegates execution to [`Query::run_turn`].
//!
//! [`Thread`]: jp_conversation::thread::Thread

use std::{
    pin::pin,
    sync::Arc,
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use indexmap::IndexMap;
use jp_attachment::Attachment;
use jp_config::{
    AppConfig, assistant::tool_choice::ToolChoice, model::id::ModelIdConfig,
    style::streaming::ProgressConfig,
};
use jp_conversation::{ConversationStream, EventId, event::ChatRequest};
use jp_inquire::prompt::TerminalPromptBackend;
use jp_llm::{DynProvider, model::ModelDetails};
use jp_mcp::{
    StartupSet,
    server::{
        CommandPlugins, PluginInit,
        builtin::{BuiltinExecutors, describe_tools::DescribeTools},
        tool_definitions,
    },
};
use jp_printer::{Printer, RegionStyle, StatusRegion};
use jp_process::SystemProcessRunner;
use jp_storage::backend::FsStorageBackend;
use jp_tool::{InvocationContext, ToolDefinition, ToolDocs};
use jp_workspace::{ConversationLock, Id as WorkspaceId};
use tracing::{debug, info, warn};
use url::Url;

use super::{
    PendingStreamTrim, Query,
    draft::{ReplyDraft, shared_draft_store},
    interrupt::{InterruptAction, TurnInterrupts},
    mcp_startup::{self, McpWait},
    mounts::load_approval_store,
    thread::build_thread,
    tool::{TerminalExecutorSource, ToolCoordinator},
    turn::TurnEnding,
    turn_loop::run_turn_loop,
};
use crate::{
    Ctx,
    access::approvals::ApprovalStore,
    cmd::{
        attachment::{attachment_url, load_conversation_attachments},
        plugin::{
            dispatch::well_known_paths,
            tool::{admit_turn_plugins, without_unadmitted_plugins},
        },
    },
    ctx::ProviderFactory,
    error::{Error, Result},
    signals::{SignalRouter, TurnInterrupt},
};

impl Query {
    /// Run one turn of a conversation against the LLM.
    ///
    /// Takes no CLI state: everything it needs is an argument, so a caller that
    /// isn't the `query` command can drive a turn too.
    ///
    /// The `lock` is proof the conversation is held for the duration (RFD 020),
    /// and it owns what it needs, so nothing here borrows the workspace.
    ///
    /// Returns how the turn ended, including a stop or an abort that arrived
    /// before its request was appended.
    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn run_turn(
        cfg: &AppConfig,
        provider: Arc<dyn DynProvider>,
        model: ModelDetails,
        signals: &SignalRouter,
        mcp_client: &jp_mcp::Client,
        root: Utf8PathBuf,
        interactive: bool,
        attachments: &[Attachment],
        lock: &ConversationLock,
        tool_choice: ToolChoice,
        tools: &[ToolDefinition],
        printer: Arc<Printer>,
        approvals: Arc<ApprovalStore>,
        command_plugins: CommandPlugins,
        chat_request: ChatRequest,
        invocation: InvocationContext,
        pending_trim: PendingStreamTrim,
        turn_interrupt: TurnInterrupt,
        interrupts: TurnInterrupts,
        reply_draft: ReplyDraft,
    ) -> Result<TurnEnding> {
        // Build docs map from the resolved definitions for describe_tools.
        let docs_map: IndexMap<String, ToolDocs> = tools
            .iter()
            .map(|t| (t.name.clone(), t.docs.clone()))
            .collect();
        let builtin_executors =
            BuiltinExecutors::new().register("describe_tools", DescribeTools::new(docs_map));
        let (executor_source, execution_owner) = TerminalExecutorSource::start_with_metadata(
            builtin_executors,
            Arc::new(SystemProcessRunner),
            command_plugins,
            tools,
            &cfg.conversation.tools,
            approvals,
            invocation.clone(),
            mcp_client,
            root.clone(),
            provider.mcp_tool_metadata(&model),
        )
        .await?;
        // Use the definitions advertised by the service (which wrap fan-out
        // tools in their batch envelope) for the provider request.
        let tools = executor_source.advertised();
        let tool_coordinator =
            ToolCoordinator::new(cfg.conversation.tools.clone(), Box::new(executor_source))
                .with_interrupt(cfg.interrupt.tool_call.clone());
        let prompt_backend = Arc::new(TerminalPromptBackend);

        let result = Box::pin(run_turn_loop(
            provider,
            &model,
            cfg,
            signals,
            &root,
            invocation,
            interactive,
            attachments,
            lock,
            tool_choice,
            &tools,
            printer,
            prompt_backend,
            tool_coordinator,
            chat_request,
            pending_trim,
            turn_interrupt,
            interrupts,
            reply_draft,
        ))
        .await;
        if let Err(error) = execution_owner.shutdown().await {
            if result.is_ok() {
                return Err(error.into());
            }
            warn!(%error, "MCP execution service cleanup failed");
        }
        result
    }
}

/// Everything a turn needs, gathered in one place.
///
/// Collecting reads the context; running does not.
/// That split is what lets a turn be driven by a caller that is not the `query`
/// command, without handing it the whole CLI context.
pub(crate) struct TurnInputs {
    /// The effective configuration for this turn, already alias-resolved.
    config: Arc<AppConfig>,

    /// Where an interrupt reaches the turn, and where the turn registers its
    /// own handler for the duration.
    signals: SignalRouter,

    /// Resolves MCP tools and reads MCP resources.
    mcp_client: jp_mcp::Client,

    /// The workspace root, which tool commands and attachments resolve against.
    workspace_root: Utf8PathBuf,

    /// Whether a user is there to answer a prompt or approve a tool call.
    interactive: bool,

    /// What the assistant is given alongside the conversation, in declaration
    /// order.
    ///
    /// The order reaches the provider: every attachment is sent as a document
    /// in this order, numbered by its position.
    attachments: Vec<Attachment>,

    /// Where the turn's output goes.
    printer: Arc<Printer>,

    /// Standing decisions about which tool calls may run unattended.
    approvals: Arc<ApprovalStore>,

    /// The command plugins admitted for this turn, sharing `config` with it.
    ///
    /// Tools from unadmitted plugins are omitted from the turn.
    command_plugins: CommandPlugins,

    /// The request that starts the turn.
    chat_request: ChatRequest,

    /// Named in the tool invocation context, so a tool can scope state it
    /// persists to the workspace the call came from.
    workspace_id: WorkspaceId,

    /// A `--replay` trim to apply at the turn-start commit point.
    pending_trim: PendingStreamTrim,

    /// MCP servers starting in the background, awaited by [`TurnInputs::run`].
    mcp_servers: StartupSet,

    /// Interrupts aimed at this turn by whoever asked for it.
    ///
    /// A turn typed at a terminal is interrupted through the signal router and
    /// takes [`TurnInterrupts::none`]; a turn asked for from elsewhere is
    /// reached through here.
    interrupts: TurnInterrupts,

    /// Builds the provider for the turn's model.
    providers: Arc<dyn ProviderFactory>,

    /// The storage that holds saved query drafts, where a reply the user backs
    /// out of with `Esc` is kept.
    ///
    /// `None` under `--no-persist`, and without filesystem storage.
    draft_store: Option<Arc<FsStorageBackend>>,

    /// The query draft's revision when the request was sent, which a saved
    /// reply may replace; `None` for no draft.
    draft_at_send: Option<String>,
}

impl TurnInputs {
    /// Collect what a turn needs from the context.
    ///
    /// This is the half that reads [`Ctx`]; [`Self::run`] reads none of it, so
    /// the turn can be driven by a caller that has no CLI context to hand over.
    /// The split is about what each half needs, not about how long it takes: an
    /// attachment here can fetch over HTTP, call the GitHub API, or shell out,
    /// and this waits for all of them.
    ///
    /// `printer` is where the turn's output goes: the terminal's printer for a
    /// turn typed there, or a sink printer, which writes nothing, for a turn
    /// started from somewhere with no terminal attached.
    ///
    /// `interactive` says whether a person can answer a prompt for this turn.
    /// It is the caller's to state rather than the context's to report: a turn
    /// asked for over a protocol has nobody at the terminal the host happens to
    /// be running in, and a tool that stopped to ask would block on a read that
    /// no answer is coming for.
    pub(crate) async fn collect(
        ctx: &Ctx,
        config: Arc<AppConfig>,
        chat_request: ChatRequest,
        pending_trim: PendingStreamTrim,
        mcp_servers: StartupSet,
        printer: Arc<Printer>,
        interactive: bool,
        interrupts: TurnInterrupts,
    ) -> Result<Self> {
        let urls: Vec<Url> = config
            .conversation
            .attachments
            .iter()
            .map(attachment_url)
            .collect::<Result<Vec<_>>>()?;

        // One group per URL, in declaration order, flattened into the order
        // the provider receives them in.
        let attachments: Vec<Attachment> = load_conversation_attachments(ctx, urls)
            .await?
            .into_iter()
            .flatten()
            .collect();

        debug!(count = attachments.len(), "Attachments loaded.");

        // Admitted here, before the turn starts, so a prompt asking whether to
        // trust a plugin binary never opens inside a tool call.
        //
        // The turn's config, not the context's: a plugin serving a tool sees
        // the options this query resolved, including conversation config and
        // `--cfg`, rather than resolving its own from the root.
        let command_plugins = admit_turn_plugins(&config, interactive, &printer, PluginInit {
            workspace_id: ctx.workspace.id().to_string(),
            storage: ctx.storage_path().map(ToOwned::to_owned),
            paths: well_known_paths(ctx.user_storage_path()),
            config: config.clone(),
            log_level: ctx.term.args.verbose,
        })?;

        Ok(Self {
            workspace_root: ctx.workspace.root().to_path_buf(),
            approvals: Arc::new(load_approval_store(ctx.fs_backend.as_deref())),
            command_plugins,
            workspace_id: ctx.workspace.id().clone(),
            signals: ctx.signals.clone(),
            mcp_client: ctx.mcp_client.clone(),
            printer,
            interactive,
            attachments,
            mcp_servers,
            chat_request,
            pending_trim,
            config,
            interrupts,
            providers: ctx.providers.clone(),
            draft_store: shared_draft_store(ctx),
            draft_at_send: None,
        })
    }

    /// Record the query draft's revision when the request was sent, as
    /// `draft_fingerprint` reports it.
    ///
    /// A reply the user backs out of replaces the draft only while it is still
    /// that one, so a draft written elsewhere during the turn is kept.
    /// Without this, a reply is saved only when there is no draft.
    #[must_use]
    pub(crate) fn with_draft_at_send(mut self, revision: Option<String>) -> Self {
        self.draft_at_send = revision;
        self
    }

    /// Finish preparing, then run the turn.
    ///
    /// Borrows only the lock, which owns itself, so this can run on a task of
    /// its own, which is where the waiting belongs.
    /// `stream` is the snapshot the thread is assembled from.
    pub(crate) async fn run(
        self,
        lock: &ConversationLock,
        stream: ConversationStream,
        mut turn_interrupt: TurnInterrupt,
    ) -> Result<TurnEnding> {
        let cfg = &self.config;
        let mut interrupts = self.interrupts;

        let model_id = cfg.assistant.model.id.resolved()?;
        let provider = self
            .providers
            .provider(model_id.provider, &cfg.providers.llm)?;

        // Model metadata lookup and MCP tool listing can both require network
        // round trips; run them concurrently.
        let lookup = async {
            debug!(model = %model_id, "Fetching model details.");
            let model = provider.model_details(&model_id.name).await?;
            debug!(model = model.name(), "Model details resolved.");
            Ok::<_, Error>(model)
        };
        let prepare_tools = resolve_tools(
            cfg,
            &self.printer,
            &self.mcp_client,
            &self.command_plugins,
            self.mcp_servers,
        );
        let show_lookup = |elapsed| {
            claim_lookup_region(
                &self.printer,
                &cfg.style.streaming.progress,
                model_id,
                elapsed,
            )
        };

        let (tools, model) = tokio::select! {
            result = await_tools_and_model(prepare_tools, lookup, show_lookup) => result?,

            notified = turn_interrupt.recv() => {
                // Nothing has been appended to the conversation yet: the request
                // is added at the turn-start commit point inside the loop below.
                // So there is nothing to commit and nothing to sanitize, and
                // dropping the guards releases the lock.
                if let Some(notice) = notified {
                    notice.handled();
                }
                info!("Interrupted while preparing; the turn did not start.");
                return Ok(TurnEnding::Stopped);
            }

            // A client's stop, for the same span: nothing has been appended, so
            // ending here leaves the conversation as it was. A reply is held for
            // the turn to take once its own request is in place.
            Some(action) = interrupts.next_stop() => {
                info!(?action, "Stopped by a client while preparing; the turn did not start.");
                return Ok(ended_before_start(&action));
            }
        };

        let thread = build_thread(stream, self.attachments, &cfg.assistant)?;
        debug!(
            events = thread.events.len(),
            attachments = thread.attachments.len(),
            "Thread assembled."
        );

        // Sanitize any structural issues (orphaned tool calls, missing user
        // messages, etc.) before sending the stream to the provider.
        lock.as_mut().update_events(ConversationStream::sanitize);

        Query::run_turn(
            cfg,
            provider,
            model,
            &self.signals,
            &self.mcp_client,
            self.workspace_root,
            self.interactive,
            &thread.attachments,
            lock,
            cfg.assistant.tool_choice.clone(),
            &tools,
            self.printer,
            self.approvals,
            self.command_plugins,
            self.chat_request,
            // Built from the lock the turn actually runs against, so it cannot
            // name one conversation while the events land in another.
            InvocationContext {
                workspace_id: self.workspace_id.into_string(),
                conversation_id: lock.id().to_string(),
            },
            self.pending_trim,
            turn_interrupt,
            interrupts,
            ReplyDraft::new(self.draft_store, lock.id(), self.draft_at_send),
        )
        .await
    }
}

/// Wait for required MCP servers to start, then resolve tool definitions.
///
/// One status row covers both phases, shown once they take longer than
/// `style.mcp_startup.delay_secs`.
async fn resolve_tools(
    cfg: &AppConfig,
    printer: &Printer,
    mcp_client: &jp_mcp::Client,
    command_plugins: &CommandPlugins,
    mcp_servers: StartupSet,
) -> Result<Vec<ToolDefinition>> {
    let offered = without_unadmitted_plugins(cfg.conversation.tools.iter(), command_plugins);

    // Without this check a turn with no MCP server at all would claim the row,
    // and flash it when the delay is set to zero.
    let waits_on_mcp =
        !mcp_servers.joins.is_empty() || offered.iter().any(|(_, tool)| tool.source().is_mcp());
    let wait = if waits_on_mcp {
        McpWait::claim(printer, &cfg.style.mcp_startup)
    } else {
        McpWait::none()
    };

    let waited = Instant::now();
    let skipped = wait.wait_for_startup(mcp_servers).await?;
    debug!(
        elapsed_ms = waited.elapsed().as_millis(),
        "MCP servers ready."
    );

    let forced_tool = cfg.assistant.tool_choice.function_name();
    let tools = tool_definitions(offered.into_iter(), mcp_client, forced_tool, |pending| {
        wait.show_listing(pending);
    })
    .await;

    // Drop the status row first so skipped-server reports print on a clean
    // line.
    drop(wait);
    mcp_startup::report_skipped_servers(printer, cfg, &skipped);
    let tools = tools?;
    debug!(count = tools.len(), forced_tool, "Tools resolved.");

    Ok(tools)
}

/// Concurrently await tool resolution and model metadata lookup.
///
/// If the model lookup is still running after tool resolution completes, calls
/// `show_lookup` with the elapsed duration and keeps the returned status row
/// visible until the lookup finishes.
/// Fails immediately if either future errors.
async fn await_tools_and_model<T>(
    tools: impl Future<Output = Result<T>>,
    lookup: impl Future<Output = Result<ModelDetails>>,
    show_lookup: impl FnOnce(Duration) -> StatusRegion,
) -> Result<(T, ModelDetails)> {
    let started = Instant::now();
    let mut tools = pin!(tools);
    let mut lookup = pin!(lookup);
    let mut model = None;

    let tools = loop {
        tokio::select! {
            result = &mut lookup, if model.is_none() => model = Some(result?),
            result = &mut tools => break result?,
        }
    };

    let model = if let Some(model) = model {
        model
    } else {
        let _row = show_lookup(started.elapsed());
        lookup.await?
    };

    Ok((tools, model))
}

/// Claim a status row for an in-flight model lookup.
///
/// The displayed timer includes `elapsed` time already spent, and the row
/// appears once total elapsed time reaches
/// `style.streaming.progress.delay_secs`.
/// Returns an inert region when `style.streaming.progress.show` is false or the
/// terminal is non-interactive.
fn claim_lookup_region(
    printer: &Printer,
    config: &ProgressConfig,
    model: &ModelIdConfig,
    elapsed: Duration,
) -> StatusRegion {
    if !config.show {
        return StatusRegion::inert();
    }

    let delay = Duration::from_secs(config.delay_secs.into()).saturating_sub(elapsed);
    let model = model.to_string();
    printer.status_region(RegionStyle::new(
        delay,
        Duration::from_millis(config.interval_ms.into()),
        move |secs, _| lookup_line(&model, secs + elapsed.as_secs_f64()),
    ))
}

/// Format the status row for a model metadata lookup.
fn lookup_line(model: &str, secs: f64) -> String {
    format!("⏱ Looking up model {model}… {secs:.1}s")
}

/// Return the [`EventId`] of the conversation's last [`ChatRequest`], if any.
///
/// Captured before a turn runs and compared afterward to check whether the turn
/// appended its request: a turn stopped before its start leaves the stream's
/// requests unchanged, whereas a started turn appends a request with a fresh
/// [`EventId`].
/// Stream sanitization before the turn may add or remove a `TurnStart`, but
/// never a `ChatRequest`.
pub(crate) fn last_request_id(events: &ConversationStream) -> Option<EventId> {
    events
        .iter_events_by_turn()
        .filter(|entry| entry.is_chat_request())
        .last()
        .map(|entry| entry.event_id.clone())
}

/// Map a pre-start client interrupt to its [`TurnEnding`].
///
/// [`TurnInterrupts::next_stop`] only yields `Stop` or `Abort`; replies stay
/// queued until the turn starts.
fn ended_before_start(action: &InterruptAction) -> TurnEnding {
    match action {
        InterruptAction::Abort => TurnEnding::Aborted,
        _ => TurnEnding::Stopped,
    }
}

#[cfg(test)]
#[path = "turn_start_tests.rs"]
mod tests;
