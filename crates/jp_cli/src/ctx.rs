use std::{
    collections::HashSet,
    io::{self, IsTerminal as _},
    sync::Arc,
    time::Duration,
};

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use jiff::Timestamp;
use jp_clock::Clock;
use jp_config::{
    AppConfig, PartialAppConfig, conversation::tool::ToolSource, model::id::ProviderId,
    providers::llm::LlmProviderConfig,
};
use jp_inquire::{release_terminal, terminal_held};
use jp_llm::{DynProvider, provider};
use jp_mcp::{ServiceLease, StartupSet, id::McpServerId};
use jp_printer::Printer;
use jp_storage::backend::{DryRunRecovery, FsStorageBackend, NullRecoveryBackend, RecoveryBackend};
use jp_task::TaskHandler;
use jp_workspace::{Workspace, session::Session};
use tokio::runtime::{Handle, Runtime};
use tracing::warn;

use crate::{
    Globals, Result, bootstrap::ExecutionContext, config_pipeline::ConfigResetEvents,
    format::sanitize_mode, shutdown::ShutdownBudgets, signals::SignalRouter,
};

/// Context for the CLI application
pub(crate) struct Ctx {
    /// The bootstrap-resolved execution context: launch cwd, selected checkout
    /// root, and the working directory for spawned children (RFD 087).
    pub(crate) exec: ExecutionContext,

    /// The workspace.
    pub(crate) workspace: Workspace,

    /// Filesystem-specific backend for path queries, config loading, and
    /// file-level cleanup.
    /// `None` when running with an in-memory backend.
    pub(crate) fs_backend: Option<Arc<FsStorageBackend>>,

    /// Backend for inspecting, diagnosing, repairing, and removing
    /// conversations that fail validation; see [`recovery_backend`].
    pub(crate) recovery: Arc<dyn RecoveryBackend>,

    /// Merged file/CLI configuration.
    config: Arc<AppConfig>,

    /// Global CLI arguments.
    pub(crate) term: Term,

    /// The resolved terminal session identity, if any.
    ///
    /// `None` when no session could be detected (e.g. no controlling terminal,
    /// no `$JP_SESSION`, and no recognized terminal env vars).
    pub(crate) session: Option<Session>,

    /// The printer for output.
    pub(crate) printer: Arc<Printer>,

    /// MCP client for interacting with MCP servers.
    pub(crate) mcp_client: jp_mcp::Client,

    pub(crate) task_handler: jp_task::TaskHandler,

    /// Routes OS signals: Ctrl-C escalation, scoped interrupt handlers, and the
    /// root shutdown token.
    pub(crate) signals: SignalRouter,

    /// The time the command has claimed to stop its work in, once a graceful
    /// shutdown is requested.
    pub(crate) shutdown_budgets: ShutdownBudgets,

    /// A `--cfg` reset keyword's persistence payload ([RFD 038]).
    ///
    /// `Some` when the invocation's `--cfg` list contained `NONE` or
    /// `WORKSPACE`; the query command appends the corresponding events to a
    /// continuing conversation's stream.
    ///
    /// [RFD 038]: https://jp.computer/rfd/038
    pub(crate) config_reset: Option<ConfigResetEvents>,

    runtime: Runtime,

    /// Clock used by [`Ctx::now`].
    clock: Arc<dyn Clock>,

    /// Factory that constructs the LLM provider for each turn's model.
    pub(crate) providers: Arc<dyn ProviderFactory>,
}

/// Constructs the LLM provider for a model.
pub(crate) trait ProviderFactory: Send + Sync {
    /// Construct the provider `id` from `config`.
    ///
    /// # Errors
    ///
    /// Returns an error if the provider cannot be constructed (for example,
    /// when a required API key is missing).
    fn provider(&self, id: ProviderId, config: &LlmProviderConfig) -> Result<Arc<dyn DynProvider>>;
}

/// Production [`ProviderFactory`] that builds providers from
/// [`LlmProviderConfig`].
pub(crate) struct ConfiguredProviders;

impl ProviderFactory for ConfiguredProviders {
    fn provider(&self, id: ProviderId, config: &LlmProviderConfig) -> Result<Arc<dyn DynProvider>> {
        Ok(Arc::from(provider::get_provider(id, config)?))
    }
}

pub(crate) struct Term {
    /// Global CLI arguments.
    pub(crate) args: Globals,

    /// Whether or not stdout is connected to a TTY.
    ///
    /// If you pipe (|) or redirect (>) the output, stdout is connected to a
    /// pipe or a regular file, respectively.
    /// These are not managed by the TTY subsystem.
    ///
    /// Answers "can the consumer of my output handle ANSI escapes?" — output
    /// format resolution, spinners, cursor control, OSC sequences.
    /// For "can a user answer a prompt?", use [`Self::interactive`] ([RFD
    /// 048]).
    ///
    /// [RFD 048]: https://jp.computer/rfd/048
    pub(crate) is_tty: bool,

    /// Whether a user is present to answer prompts.
    ///
    /// Gates tool permission and result prompts, conversation confirmations
    /// (`rm`, `archive`), label resolution, title selection, lock-timeout
    /// handling, plugin approval, and the editor's re-open confirmation.
    /// Distinct from [`Self::is_tty`], which asks whether output can carry ANSI
    /// escapes ([RFD 048]).
    ///
    /// [RFD 048]: https://jp.computer/rfd/048
    pub(crate) interactive: bool,

    /// Width in columns to lay output out against.
    ///
    /// The controlling terminal's width when stdout is a TTY, or the width the
    /// caller declared with `--width`.
    /// `None` when stdout is piped or redirected without a declared width, so
    /// list output keeps its full width for machine consumption rather than
    /// wrapping to a guessed size.
    pub(crate) width: Option<u16>,
}

impl Ctx {
    /// Create a new context with the given workspace.
    ///
    /// [`Ctx::now`] reads the current time from `clock`.
    /// Providers are built with [`ConfiguredProviders`] until a caller replaces
    /// [`Ctx::providers`].
    pub(crate) fn new(
        exec: ExecutionContext,
        workspace: Workspace,
        fs_backend: Option<Arc<FsStorageBackend>>,
        runtime: Runtime,
        args: Globals,
        config: impl Into<Arc<AppConfig>>,
        session: Option<Session>,
        printer: Printer,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let config = config.into();
        let escalation_cooldown =
            Duration::from_secs(config.interrupt.escalation_cooldown_secs.into());
        let mcp_client = jp_mcp::Client::new(config.providers.mcp.clone().into_map())
            .with_child_cwd(exec.child_cwd().map(|cwd| cwd.as_std_path().to_path_buf()));

        let is_tty = io::stdout().is_terminal();
        let width = printer.output_width().columns();

        // Every command prints through this printer, so its floor is what keeps
        // stored text from reaching the terminal unfiltered when a command does
        // not filter it itself.
        printer.set_sanitize_mode(sanitize_mode(config.style.sanitize));

        let interactive = crate::interactive(args.no_interactive, is_tty);

        let recovery = recovery_backend(fs_backend.as_ref(), workspace.persists());

        Self {
            exec,
            workspace,
            fs_backend,
            recovery,
            config,
            term: Term {
                args,
                is_tty,
                interactive,
                width,
            },
            session,
            printer: Arc::new(printer),
            mcp_client,
            task_handler: TaskHandler::default(),
            signals: SignalRouter::new(&runtime, escalation_cooldown),
            shutdown_budgets: ShutdownBudgets::default(),
            config_reset: None,
            runtime,
            clock,
            providers: Arc::new(ConfiguredProviders),
        }
    }

    /// The current time, read from the context's clock.
    pub(crate) fn now(&self) -> DateTime<Utc> {
        to_chrono(self.clock.now())
    }

    /// Returns the storage path, if filesystem storage is configured.
    pub(crate) fn storage_path(&self) -> Option<&Utf8Path> {
        self.fs_backend
            .as_deref()
            .map(FsStorageBackend::storage_path)
    }

    /// Returns the user storage path, if filesystem storage is configured.
    pub(crate) fn user_storage_path(&self) -> Option<&Utf8Path> {
        self.fs_backend
            .as_deref()
            .and_then(FsStorageBackend::user_storage_path)
    }

    /// Get immutable access to the configuration.
    ///
    /// NOTE: There is *NO* mutable access to the configuration *after*
    /// configuration initialization.
    /// This is to simplify the cognetive complexity of configuration lifecycle
    /// management throughout the lifetime of the CLI application.
    ///
    /// Any changes to the configuration should be done using the "partial
    /// configuration" API in [`jp_config`] *before* constructing the final
    /// [`AppConfig`] object.
    pub(crate) fn config(&self) -> Arc<AppConfig> {
        self.config.clone()
    }

    /// Install a resolved config for one scoped run, returning the previous
    /// one.
    ///
    /// A `jp` invocation resolves config once and treats it as fixed, which is
    /// why there is otherwise no way to change it here.
    /// A long-running host is the exception: it serves many conversations from
    /// one process, and a turn has to run under the config of the conversation
    /// it belongs to, its persona, its enabled tools, its model.
    /// Swap before the turn and swap back after.
    ///
    /// Takes an already-resolved [`AppConfig`], so this stays a substitution
    /// rather than a mutation: assembling a config is still the partial API's
    /// job.
    pub(crate) fn swap_config(&mut self, config: Arc<AppConfig>) -> Arc<AppConfig> {
        self.printer
            .set_sanitize_mode(sanitize_mode(config.style.sanitize));
        std::mem::replace(&mut self.config, config)
    }

    /// Get a runtime handle.
    pub(crate) fn handle(&self) -> &Handle {
        self.runtime.handle()
    }

    /// Activate and deactivate MCP servers based on the active conversation
    /// context, for a turn that has the MCP client to itself.
    ///
    /// Servers the turn does not need are stopped.
    /// See [`Self::active_mcp_servers`] for `forced_tool`.
    pub(crate) async fn configure_active_mcp_servers(
        &mut self,
        forced_tool: Option<&str>,
    ) -> Result<StartupSet> {
        let server_ids = self.active_mcp_servers(forced_tool);
        let handle = self.handle().clone();

        Ok(self.mcp_client.run_services(server_ids, handle).await?)
    }

    /// Start the MCP servers the active conversation context needs, for a turn
    /// that shares the MCP client with other turns.
    ///
    /// Servers the turn does not need are left running: another turn may be
    /// mid-tool-call on one of them.
    /// The client's servers stop once the lease of every turn using it is
    /// released.
    /// See [`Self::active_mcp_servers`] for `forced_tool`.
    pub(crate) async fn lease_active_mcp_servers(
        &mut self,
        forced_tool: Option<&str>,
    ) -> Result<(StartupSet, ServiceLease)> {
        let server_ids = self.active_mcp_servers(forced_tool);
        let handle = self.handle().clone();

        Ok(self.mcp_client.lease_services(server_ids, handle).await?)
    }

    /// The MCP servers behind the tools the active conversation context
    /// enables.
    ///
    /// `forced_tool` names a tool the turn runs even though it is disabled (`jp
    /// query -u NAME`).
    /// Its backing server has to start regardless of the tool's enable state,
    /// or `tool_definitions` drops the tool again as unreachable and the forced
    /// choice cannot be satisfied.
    fn active_mcp_servers(&self, forced_tool: Option<&str>) -> HashSet<McpServerId> {
        let mut server_ids = HashSet::new();

        for (name, cfg) in self.config.conversation.tools.iter() {
            if !cfg.is_enabled() && forced_tool != Some(name) {
                continue;
            }

            let ToolSource::Mcp { server, .. } = &cfg.source() else {
                continue;
            };

            server_ids.insert(McpServerId::new(server));
        }

        server_ids
    }
}

/// A trait for converting any type into a partial [`AppConfig`].
pub(crate) trait IntoPartialAppConfig {
    /// Apply CLI flag overrides to the partial config.
    ///
    /// `merged_config` may contain the full configuration for validation when
    /// `partial` is incomplete.
    fn apply_cli_config(
        &self,
        workspace: Option<&Workspace>,
        partial: PartialAppConfig,
        merged_config: Option<&PartialAppConfig>,
    ) -> std::result::Result<PartialAppConfig, Box<dyn std::error::Error + Send + Sync>>;
}

impl Drop for Ctx {
    fn drop(&mut self) {
        // If shutdown abandoned a prompt on its background thread, restore the
        // terminal before shutting down the printer.
        if terminal_held() {
            // Clear any active region background so the erase sequence does not
            // fill with shaded background color.
            self.printer.set_prompt_background(None);

            if let Err(error) = release_terminal(&mut self.printer.prompt_writer()) {
                warn!(%error, "Failed to restore the terminal an open prompt held.");
            }
        }

        self.printer.shutdown();
    }
}

/// Build the [`RecoveryBackend`] for `fs`, wrapping it in [`DryRunRecovery`]
/// when `persist` is `false` (`--no-persist`).
pub(crate) fn recovery_backend(
    fs: Option<&Arc<FsStorageBackend>>,
    persist: bool,
) -> Arc<dyn RecoveryBackend> {
    match fs {
        None => Arc::new(NullRecoveryBackend),
        Some(fs) if persist => Arc::clone(fs) as Arc<dyn RecoveryBackend>,
        Some(fs) => Arc::new(DryRunRecovery::new(Arc::clone(fs) as _)),
    }
}

/// `now` as chrono, which the rest of `jp_cli` reads until it moves to jiff
/// (T-1mf9dpb).
fn to_chrono(now: Timestamp) -> DateTime<Utc> {
    const NANOS_PER_SECOND: i32 = 1_000_000_000;

    // jiff signs the sub-second part like the whole timestamp; chrono wants
    // whole seconds rounded down and a non-negative remainder.
    let nanos = now.subsec_nanosecond();
    let (seconds, nanos) = if nanos < 0 {
        (now.as_second() - 1, nanos + NANOS_PER_SECOND)
    } else {
        (now.as_second(), nanos)
    };

    // jiff's range, the years -9999 to 9999, lies inside chrono's, so every
    // reading converts and the fallback is never taken.
    DateTime::from_timestamp(seconds, nanos.unsigned_abs()).unwrap_or(DateTime::<Utc>::MAX_UTC)
}

#[cfg(test)]
pub(crate) mod tests;
