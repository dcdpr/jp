mod access;
mod bootstrap;
mod cli;
mod cmd;
mod config_pipeline;
mod ctx;
mod deferred_report;
mod editor;
mod error;
mod format;
mod load_failure;
mod logging;
mod output;
mod parser;
mod render;
mod runtime;
mod schema;
mod session;
mod shared;
mod shutdown;
mod signals;
mod terminal_colors;
mod trash_restore;
mod workspace_load;

use std::{
    env, fmt,
    io::{self, IsTerminal as _, stdout},
    process::ExitCode,
    str::FromStr,
    sync::Arc,
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf, absolute_utf8};
use cmd::Commands;
use crossterm::terminal;
use ctx::{Ctx, IntoPartialAppConfig, recovery_backend};
use error::{Error, Result};
use jp_clock::SystemClock;
use jp_config::{
    AppConfig, PartialAppConfig,
    assignment::KvAssignment,
    fs::user_global_config_dir,
    util::{
        build, load_envs, load_partial_at_path, load_partial_at_path_recursive,
        load_partials_with_inheritance, log_load_diagnostics,
    },
};
use jp_inquire::prompt::TerminalPromptBackend;
use jp_printer::{Chrome, OutputFormat, OutputWidth, Printer, RegionStyle};
use jp_storage::backend::FsStorageBackend;
use jp_term::table::{DetailRow, Details, details, details_markdown};
use jp_workspace::{ConversationHandle, DEFAULT_STORAGE_DIR, Workspace, session::Session};
use relative_path::RelativePath;
use serde_json::Value;
use tracing::trace;

pub(crate) use crate::cli::{Cli, Globals, Spelling};
pub use crate::runtime::{num_threads, worker_threads};
use crate::{
    bootstrap::WorkspaceRequirement,
    cli::flag::{ArgPrompts, Parsed},
    cmd::{plugin::help::print_root_section, target::resolve_request},
    config_pipeline::{ConfigPipeline, ConfigReset, ConfigResetEvents},
    logging::{TracingGuard, configure_logging, logs_to_stderr},
    runtime::build_runtime,
    shutdown::{on_shutdown, until_shutdown},
    terminal_colors::Probe,
    workspace_load::{
        LoadIntent, cleanup_workspace_session_records, load_workspace, prepare_conversation_store,
    },
};

/// The per-user data subdirectory holding one directory per known workspace
/// (`<slug>-<id>`), each with its roots registry (RFD 087).
const USER_WORKSPACES_DIR: &str = "workspace";

#[expect(dead_code)]
const DEFAULT_VARIABLE_PREFIX: &str = "JP_";

/// The prefix used to parse a CLI argument as a path instead of a string.
const PATH_STRING_PREFIX: char = '@';

/// A reserved UPPERCASE `--cfg` keyword naming a config reset point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CfgKeyword {
    /// `NONE`: reset to program defaults, and skip implicit config loading for
    /// the whole invocation.
    None,
    /// `WORKSPACE`: reset to the workspace's resolved config.
    Workspace,
}

#[derive(Debug, Clone)]
pub(crate) enum KeyValueOrPath {
    KeyValue(KvAssignment),
    Path(Utf8PathBuf),
    Keyword(CfgKeyword),
}

impl FromStr for KeyValueOrPath {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        // String prefixed with `@` is always a path.
        if let Some(s) = s.strip_prefix(PATH_STRING_PREFIX) {
            return Ok(Self::Path(Utf8PathBuf::from(s.trim())));
        }

        // Reserved UPPERCASE keywords are matched exactly, before any other
        // resolution.
        // A file literally named `NONE` or `WORKSPACE` is reachable through
        // the `@` prefix above or a path-style prefix such as `./NONE`.
        if s == "NONE" {
            return Ok(Self::Keyword(CfgKeyword::None));
        }
        if s == "WORKSPACE" {
            return Ok(Self::Keyword(CfgKeyword::Workspace));
        }

        // A JSON object is treated as a root-level config assignment that
        // merges each top-level key individually.
        if s.starts_with('{') {
            let value: serde_json::Value =
                serde_json::from_str(s).map_err(|e| Error::CliConfig(e.to_string()))?;
            if !value.is_object() {
                return Err(Error::CliConfig(
                    "--cfg JSON value must be an object".into(),
                ));
            }
            return Ok(Self::KeyValue(KvAssignment::root_json(value)));
        }

        // String without `=` is always a path.
        if !s.contains('=') {
            return Ok(Self::Path(Utf8PathBuf::from(s.trim())));
        }

        // Anything else is parsed as a key-value pair.
        s.parse().map(Self::KeyValue).map_err(Into::into)
    }
}

/// The format of the CLI output written to stdout.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum CliFormat {
    /// Automatically detect: use "text-pretty" for terminals, "text" otherwise.
    #[default]
    Auto,

    /// Plain text output.
    /// No ANSI colors or unicode decorations.
    Text,

    /// Pretty-printed text output.
    /// Includes ANSI colors, unicode decorations, and hyperlinks.
    TextPretty,

    /// Compact JSON output.
    Json,

    /// Pretty-printed multi-line JSON output.
    JsonPretty,
}

/// Whether a user is present to answer prompts.
///
/// A terminal is the evidence that someone is watching; `no_interactive` is the
/// user overriding that evidence.
/// Deliberately independent of whether output can carry ANSI escapes ([RFD
/// 048]) — a piped `jp c ls` still has a user behind it.
///
/// [RFD 048]: https://jp.computer/rfd/048
const fn interactive(no_interactive: bool, terminal: bool) -> bool {
    !no_interactive && terminal
}

/// Whether a user is present to answer a workspace or conversation picker.
///
/// Both resolve before a [`Ctx`] exists, so they cannot read
/// `Term::interactive` and take the terminal signal from stdin themselves.
pub(crate) fn stdin_interactive(no_interactive: bool) -> bool {
    interactive(no_interactive, io::stdin().is_terminal())
}

/// Whether `name` names an environment variable set to an opt-in value.
///
/// Only `1` and `true` count.
/// Every other value, including `0` and the empty string, reads as unset, so
/// exporting `NAME=0` turns the behaviour off rather than on.
fn env_opt_out(name: &str) -> bool {
    env::var(name)
        .as_deref()
        .is_ok_and(|v| v == "1" || v == "true")
}

impl CliFormat {
    /// Resolve `Auto` based on TTY detection, returning the concrete
    /// [`OutputFormat`].
    #[must_use]
    pub(crate) fn resolve(self, is_tty: bool) -> OutputFormat {
        match self {
            Self::Auto if is_tty => OutputFormat::TextPretty,
            Self::Auto | Self::Text => OutputFormat::Text,
            Self::TextPretty => OutputFormat::TextPretty,
            Self::Json => OutputFormat::Json,
            Self::JsonPretty => OutputFormat::JsonPretty,
        }
    }
}

impl fmt::Display for Cli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entry(&"config", &self.globals.config)
            .entry(&"verbose", &self.globals.verbose)
            .entry(&"quiet", &self.globals.quiet)
            .finish()
    }
}

#[expect(clippy::print_stdout, clippy::print_stderr)]
pub fn run() -> ExitCode {
    #[cfg(feature = "dhat")]
    let _profiler = run_dhat();

    let mut cli = match Cli::try_parse_from(env::args_os()) {
        Ok(cli) => cli,
        Err(e) => {
            if e.kind() == clap::error::ErrorKind::DisplayHelp && is_root_help_request() {
                drop(e.print());
                print_root_section();
                return ExitCode::from(0);
            }
            // All other cases (subcommand help, version, errors): let clap handle it.
            e.exit();
        }
    };
    let is_tty = stdout().is_terminal();

    // Folded into the flag once here, so every consumer downstream reads one
    // field instead of re-reading the environment.
    cli.globals.no_interactive |= env_opt_out("JP_NONINTERACTIVE");

    let format = cli.globals.format.resolve(is_tty);
    let debug_enabled = env_opt_out("JP_DEBUG");

    let guard = configure_logging(
        cli.globals.verbose,
        cli.globals.quiet,
        cli.globals.log_format,
        format,
        cli.globals.log_file.as_deref(),
        cli.globals.log.as_deref(),
    );

    let trace_log_started_at =
        if debug_enabled && let Some(path) = guard.as_ref().and_then(TracingGuard::path) {
            if format.is_json() {
                let msg = serde_json::json!({ "trace_log": path.as_str() });
                eprintln!("{msg}");
            } else {
                eprintln!("Streaming trace logs to: {path}");
            }
            Some(Instant::now())
        } else {
            None
        };

    trace!(command = cli.command.name(), arguments = %cli, "Starting CLI run.");
    let (code, outcome, output) = match run_inner(cli, format) {
        Ok(()) => (0, RunOutcome::AsExpected, None),
        Err(error) => {
            let error = cmd::Error::from(error);
            let outcome = if error.expected {
                RunOutcome::AsExpected
            } else {
                RunOutcome::Failed
            };
            let (code, msg) = parse_error(error, format);
            (code, outcome, Some(msg))
        }
    };

    if let Some(output) = output
        && !output.trim().is_empty()
    {
        if code == 0 {
            println!("{output}");
        } else {
            eprintln!("{output}");
        }
    }

    if should_persist_trace_log(outcome, debug_enabled)
        && let Some(path) = guard.and_then(TracingGuard::persist)
        && trace_log_started_at
            .is_none_or(|started_at| should_repeat_trace_log_notice(started_at.elapsed()))
    {
        if format.is_json() {
            let msg = serde_json::json!({ "trace_log": path.as_str() });
            eprintln!("{msg}");
        } else {
            eprintln!("\nFull trace log written to: {path}");
        }
    }

    #[cfg(feature = "dhat")]
    eprintln!("You can view the heap profile at https://profiler.firefox.com");

    ExitCode::from(code)
}

/// How a run ended, as far as reporting its trace log goes.
#[derive(Debug, Clone, Copy)]
enum RunOutcome {
    /// The run did what was asked: it either succeeded, or exited non-zero to
    /// report a result.
    /// `jp conversation grep` exits 1 when it finds nothing.
    AsExpected,

    /// The run failed.
    Failed,
}

/// Whether to keep the run's temporary trace log.
///
/// A failed run always keeps it because the trace may explain the failure.
/// The exit status alone does not answer this, since a command can exit
/// non-zero to report a result rather than a failure.
/// Every other run makes retention opt-in through `JP_DEBUG`.
const fn should_persist_trace_log(outcome: RunOutcome, debug_enabled: bool) -> bool {
    match outcome {
        RunOutcome::Failed => true,
        RunOutcome::AsExpected => debug_enabled,
    }
}

const TRACE_LOG_REMINDER_AFTER: Duration = Duration::from_mins(5);

/// Whether enough time has passed to repeat the trace log path at completion.
fn should_repeat_trace_log_notice(elapsed: Duration) -> bool {
    elapsed >= TRACE_LOG_REMINDER_AFTER
}

/// The width to lay output out against.
///
/// A `--width` given on the command line is [`OutputWidth::Declared`], with `0`
/// meaning unknown.
/// Otherwise the controlling terminal is measured when stdout is a TTY.
///
/// [`OutputWidth::Unknown`] when stdout is piped or redirected and no width was
/// given, so output keeps its full width for machine consumption rather than
/// being laid out against a guessed size.
fn detect_output_width(declared: Option<u16>) -> OutputWidth {
    if let Some(width) = declared {
        return if width > 0 {
            OutputWidth::Declared(width)
        } else {
            OutputWidth::Unknown
        };
    }

    if !stdout().is_terminal() {
        return OutputWidth::Unknown;
    }

    terminal::size()
        .ok()
        .map_or(OutputWidth::Unknown, |(cols, _)| {
            OutputWidth::Terminal(cols)
        })
}

/// Build the printer for a run with terminal streams, output format, chrome
/// policy, 24-bit color capability, and stderr status-region availability.
///
/// `--quiet` closes the chrome channel, which is what the flag is for: the
/// run's commentary on itself goes away and stdout keeps carrying the command's
/// data.
fn build_printer(globals: &Globals, format: OutputFormat) -> Printer {
    let chrome = if globals.quiet {
        Chrome::Silenced
    } else {
        Chrome::Shown
    };

    Printer::terminal(format)
        .with_chrome(chrome)
        .with_output_width(detect_output_width(globals.width))
        .with_true_color(terminal_colors::supports_true_color(
            env::var("COLORTERM").ok().as_deref(),
        ))
        .with_stderr_logging(logs_to_stderr(
            globals.verbose,
            globals.quiet,
            globals.log_file.as_deref(),
            globals.log.as_deref(),
        ))
}

#[expect(clippy::too_many_lines)]
fn run_inner(cli: Cli, format: OutputFormat) -> Result<()> {
    let printer = build_printer(&cli.globals, format);

    // The per-command workspace bootstrap requirement (RFD 087) drives the
    // startup dispatch: each arm performs exactly the pre-workspace work its
    // commands declared. The compiler does not tie a declaration to its arm;
    // a command declaring a requirement its arm does not handle panics at
    // that arm's `unreachable!`.
    let requirement = cli.command.workspace_requirement();

    // Only workspace loading takes long enough to overlap with the terminal
    // color query. Other paths can prompt immediately, so wait for the query
    // before dispatching.
    let loads_workspace = matches!(
        requirement,
        WorkspaceRequirement::Load | WorkspaceRequirement::Optional
    );
    if !loads_workspace {
        Probe::start(format).finish(&printer);
    }

    let (session, exec) = match requirement {
        // Nothing to resolve: `jp init` creates the workspace another command
        // would need selected, so consumers that assume a root (config loading,
        // MCP and plugin child cwd, path parsing) do not run.
        WorkspaceRequirement::None => {
            let Commands::Init(args) = cli.command else {
                unreachable!("`None` is declared by `jp init` alone");
            };

            return args
                .run(&printer, cli.globals.no_interactive)
                .map_err(Into::into);
        }

        // `jp w` takes a workspace as its subject: it resolves its own target
        // against the pre-workspace `TargetEnv` — from outside every
        // workspace, possibly to no workspace at all — so it needs a session
        // identity but never a selected root, and never a `Ctx`.
        WorkspaceRequirement::Subject => {
            let Commands::Workspace(args) = cli.command else {
                unreachable!("`Subject` is declared by `jp workspace` alone");
            };

            trace!("Resolving session identity.");
            let session = session::resolve();

            // The global `--workspace` flag names the workspace `use` and
            // `show` act on here, rather than the one the run operates from.
            let output = args
                .run(
                    &printer,
                    session.as_ref(),
                    cli.globals.persist,
                    cli.globals.workspace.as_ref(),
                    cli.globals.no_interactive,
                )
                .map_err(Into::into);

            // `jp w use` and friends mutate the user-global records, so they
            // get the same hygiene pass as a workspace-consuming run.
            cleanup_workspace_session_records();

            return output;
        }

        // Resolve the workspace root and open it read-only without running
        // trash restoration or startup validation, so `jp doctor` sees the
        // store as-is.
        WorkspaceRequirement::Diagnose => {
            let Commands::Doctor(args) = cli.command else {
                unreachable!("`Diagnose` is declared by `jp doctor` alone");
            };

            let session = session::resolve();
            let exec = bootstrap::resolve(
                cli.globals.workspace.as_ref(),
                session.as_ref(),
                cli.globals.no_interactive,
            )?;
            let (workspace, fs_backend) =
                load_workspace(&exec.root, cli.globals.persist, LoadIntent::Inspect)?;
            let recovery = recovery_backend(fs_backend.as_ref(), workspace.persists());

            return args
                .run(
                    &printer,
                    recovery.as_ref(),
                    stdin_interactive(cli.globals.no_interactive),
                    workspace.persists(),
                )
                .map_err(Into::into);
        }

        // The pre-workspace bootstrap (RFD 087): session identity and the
        // execution context (launch cwd, selected checkout root, child cwd) are
        // resolved once, before any `Workspace` is constructed, and passed
        // explicitly to their consumers below.
        //
        // An `Optional` command that finds no workspace runs without one.
        WorkspaceRequirement::Load | WorkspaceRequirement::Optional => {
            trace!("Resolving session identity.");
            let session = session::resolve();
            let exec = bootstrap::resolve_for(
                requirement,
                cli.globals.workspace.as_ref(),
                session.as_ref(),
                cli.globals.no_interactive,
            )?;
            let Some(exec) = exec else {
                Probe::start(format).finish(&printer);
                return run_without_workspace(cli, &printer, session.as_ref());
            };

            (session, exec)
        }
    };

    // A run that went somewhere other than the directory the user is standing
    // in says so, rather than leaving a days-old `jp w use` to redirect the
    // command silently.
    if let Some(notice) = exec.foreign_root_notice() {
        printer.eprintln(notice);
    }

    trace!(
        root = %exec.root,
        source = ?exec.source,
        child_cwd = ?exec.child_cwd(),
        "Bootstrapped workspace selection."
    );

    // Start after bootstrap (which may prompt) and finish before config
    // resolution (which may also prompt). Nothing in between reads terminal
    // input.
    let terminal_colors = Probe::start(format);

    let (mut workspace, fs_backend) =
        load_workspace(&exec.root, cli.globals.persist, LoadIntent::Run)?;

    let pipeline = ConfigPipeline::new(
        &cli.globals.config,
        Some(&workspace),
        fs_backend.as_deref(),
        || load_base_partial(fs_backend.as_deref(), exec.config_cwd()),
    )?;

    // Held until the run ends, whichever way it ends, so the reports follow the
    // command's own output.
    let _store_reports = prepare_conversation_store(
        fs_backend.as_deref().filter(|_| workspace.persists()),
        recovery_backend(fs_backend.as_ref(), workspace.persists()),
        pipeline.base(),
        &printer,
    )?;

    // Populate the conversation index. This does NOT load the contents of
    // individual conversations, this is done lazily as needed.
    workspace.load_conversation_index();

    terminal_colors.finish(&printer);

    let Resolved {
        command,
        config,
        handles,
        start_new,
        config_reset,
    } = resolve_config(
        cli.command,
        &pipeline,
        Some(&mut workspace),
        session.as_ref(),
        stdin_interactive(cli.globals.no_interactive),
    )?;
    let config = Arc::new(config);
    let runtime = build_runtime(cli.root.threads, "jp-worker")?;
    let mut ctx = Ctx::new(
        exec,
        workspace,
        fs_backend,
        runtime,
        cli.globals,
        config,
        session,
        printer,
        Arc::new(SystemClock),
    );
    ctx.config_reset = config_reset;
    let rt = ctx.handle().clone();

    // Run the requested command until it returns or a shutdown request ends
    // it; the teardown below then drains background tasks and cleans up stale
    // files either way.
    // `start_new` carries the interactive picker's "start a new conversation"
    // choice through to the query command, which honors it at lock time.
    let shutdown = ctx.signals.shutdown_token();
    let budgets = ctx.shutdown_budgets.clone();

    // Close any active closable prompt (such as `InlineReply`) on shutdown so
    // synchronous prompt waits unblock and `until_shutdown` can drop the
    // command.
    on_shutdown(&rt, shutdown.clone(), jp_inquire::close_all);

    let output = rt.block_on(until_shutdown(
        command.run(&mut ctx, handles, start_new),
        &shutdown,
        &budgets,
    ));

    // A shutdown request drops the command future, so a conversation scope
    // that was dirty persists from its `Drop` and records any failure on the
    // workspace — with the command's own drain gone along with the future.
    // Draining here, before the `disable_persistence` check below, is what lets
    // an interrupted unsaved run still say so.
    // Commands that reported already left nothing behind: the record yields
    // each failure once.
    let output = cmd::fold_persist_failure(output, ctx.workspace.take_persist_failure());

    if let Err(error) = output.as_ref()
        && error.disable_persistence
    {
        tracing::info!(
            error = error.to_string(),
            "Error running command. Disabling workspace persistence."
        );
        ctx.workspace.disable_persistence();

        // The state this run produced is being discarded, so background work
        // derived from it (e.g. generating a title for a conversation that
        // won't survive) is wasted. Fire the soft-cancellation token now:
        // the drain below then skips its soft wait and goes straight to the
        // 2s grace pass instead of waiting up to 10s for doomed tasks.
        ctx.task_handler.cancel_token().cancel();
    }

    // Flush the printer to ensure all queued typewriter output is fully written
    // before background tasks log any errors.
    ctx.printer.flush();

    // Drain background tasks. Shows a timer line while waiting. A graceful
    // shutdown request (Ctrl-C, an interrupt earlier in the run, or SIGTERM)
    // switches to a 2s cancellation countdown; any further Ctrl-C exits the
    // process immediately via the signal router's escalation ladder.
    let drained = rt.block_on(drain_background_tasks(&mut ctx));

    // Task sync takes conversation locks of its own — the title generator
    // persists its result — so this is the run's last write, after the drain
    // above. Held separately from the drain's own error so a failing task and an
    // unsaved conversation are not reported as the same thing.
    let output = cmd::fold_persist_failure(output, ctx.workspace.take_persist_failure());
    drained.map_err(Error::Task)?;

    // Remove ephemeral conversations that are no longer needed, but protect
    // any conversation that is active in a terminal session.
    let active_ids = ctx.workspace.all_active_conversation_ids();
    ctx.workspace.remove_ephemeral_conversations(&active_ids);

    // Remove orphaned lock files and stale session mappings.
    ctx.workspace.cleanup_stale_files(ctx.fs_backend.as_deref());

    // Bootstrap cleanup (RFD 087): the user-global session → workspace
    // records are owned by this layer, not `Workspace` — they exist before
    // any workspace is selected and can reference workspaces this run never
    // touched. The source-split rules live in
    // `WorkspaceSessionStore::cleanup`.
    cleanup_workspace_session_records();

    output.map_err(Into::into)
}

/// Run a [`WorkspaceRequirement::Optional`] command when no workspace is
/// available.
///
/// Resolves configuration through [`resolve_config`] with workspace and
/// conversation layers omitted.
fn run_without_workspace(cli: Cli, printer: &Printer, session: Option<&Session>) -> Result<()> {
    let cwd = absolute_utf8(".")?;
    let pipeline = ConfigPipeline::new(&cli.globals.config, None, None, || {
        load_base_partial(None, &cwd)
    })?;
    let Resolved {
        command, config, ..
    } = resolve_config(
        cli.command,
        &pipeline,
        None,
        session,
        stdin_interactive(cli.globals.no_interactive),
    )?;

    build_runtime(cli.root.threads, "jp-worker")?
        .block_on(command.run_without_workspace(printer, &config, &cli.globals))
        .map_err(Into::into)
}

/// Drain background tasks at end of run, with interrupt-aware cancellation.
///
/// While [`TaskHandler::sync`] runs, prints a `⏱ Finishing background tasks…
/// Ns` line on stderr after a 1s delay.
/// A graceful shutdown request — a Ctrl-C during the drain, an interrupt
/// earlier in the run, or SIGTERM — switches the line to a 2s countdown and
/// signals cancellation.
/// Any Ctrl-C after shutdown has begun exits the process immediately (the
/// signal router's escalation ladder).
///
/// [`TaskHandler::sync`]: jp_task::TaskHandler::sync
async fn drain_background_tasks(
    ctx: &mut Ctx,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if ctx.task_handler.is_empty() {
        return Ok(());
    }

    let cancel = ctx.task_handler.cancel_token();
    let printer = ctx.printer.clone();
    let shutdown = ctx.signals.shutdown_token();
    // The shutdown token only cancels once; after acting on it, stop
    // selecting on it so the loop doesn't spin on a completed future.
    let mut shutdown_watched = true;

    let mut region = printer.status_region(RegionStyle::new(
        Duration::from_secs(1),
        Duration::from_millis(100),
        |secs, _detail| format!("⏱ Finishing background tasks… {secs:.1}s"),
    ));

    let sync_fut = ctx
        .task_handler
        .sync(&mut ctx.workspace, Duration::from_secs(10));
    tokio::pin!(sync_fut);

    let result = loop {
        tokio::select! {
            biased;
            // A graceful shutdown request (pending from an interrupted
            // command, or arriving mid-drain) cancels background tasks.
            () = shutdown.cancelled(), if shutdown_watched => {
                shutdown_watched = false;
                region.release();

                cancel.cancel();
                region = printer.status_region(RegionStyle::new(
                    Duration::ZERO,
                    Duration::from_millis(100),
                    |secs, _detail| {
                        format!(
                            "⏱ Cancelling background tasks… {:.1}s",
                            (2.0 - secs).max(0.0),
                        )
                    },
                ));
            }
            result = &mut sync_fut => break result,
        }
    };

    region.release();
    result
}

/// Check if the current invocation is a root-level help request (`jp -h`).
///
/// We only inject the "Plugins:" section for root help, not for subcommand help
/// like `jp query -h`.
fn is_root_help_request() -> bool {
    let args: Vec<String> = env::args().collect();
    args.len() == 2 && (args[1] == "-h" || args[1] == "--help")
}

fn parse_error(error: cmd::Error, format: OutputFormat) -> (u8, String) {
    let cmd::Error {
        code,
        message,
        mut metadata,
        ..
    } = error;

    if !format.is_json() {
        let rows: Vec<DetailRow> = metadata
            .into_iter()
            .map(|(k, v)| {
                let value = match v {
                    Value::String(s) => s,
                    v => format!("{v:#}"),
                };
                DetailRow::scalar(k, value)
            })
            .collect();

        let rows = Details::Fields(rows);
        let rendered = if format.is_pretty() {
            details(message.as_deref(), rows, None)
        } else {
            details_markdown(message.as_deref(), rows)
        };

        return (code.into(), rendered);
    }

    let error = serde_json::json!({
        "message": message,
        "metadata": metadata,
        "code": code,
    });

    let error = if format.is_json_pretty() {
        serde_json::to_string_pretty(&error)
    } else {
        serde_json::to_string(&error)
    }
    .unwrap_or_else(|err| {
        metadata.push(("source".to_owned(), Value::String(error.to_string())));

        let error = serde_json::json!({
            "message": err.to_string(),
            "metadata": metadata,
            "code": 127,
        });

        format!("{error}")
    });

    (code.into(), error)
}

/// The error for a command whose CLI flags could not be applied.
///
/// A [`cmd::Error`] carries the run's exit status, such as the shell's
/// interrupt status for a prompt ended with Ctrl-C, and is kept whole.
/// Anything else is reported as the flags' configuration error.
fn cli_config_error(error: Box<dyn std::error::Error + Send + Sync>) -> Error {
    match error.downcast::<cmd::Error>() {
        Ok(error) => Error::Command(*error),
        Err(error) => Error::CliConfig(error.to_string()),
    }
}

/// Resolve the final [`AppConfig`] and conversation handles.
///
/// Takes the run's [`ConfigPipeline`], which holds the files + env layer and
/// the `--cfg` arguments, and finishes it:
///
/// 1. Extract `default_id` for conversation resolution (loading-time only).
/// 2. Resolve conversation handles from the command's load request.
/// 3. Merge per-conversation config layer.
/// 4. Settle the command's arguments whose meaning depends on the
///    configuration, then apply its CLI flag overrides via
///    [`IntoPartialAppConfig`].
/// 5. Consume `default_id` so it doesn't leak into the runtime config.
/// 6. Build the final [`AppConfig`].
///
/// Without a `workspace`, steps 1 to 3 are skipped: there is no conversation to
/// resolve or take a layer from.
///
/// Step 2 can open the conversation picker, which happens here rather than in
/// the command because the conversation it selects supplies a config layer.
/// Step 4 can ask the user to confirm what an argument means, since that too
/// depends on the configuration.
/// `interactive` decides whether either prompt is available; without it, a
/// target that resolves to nothing fails with keyword help, and an argument
/// that needs confirming is refused.
pub(crate) fn resolve_config(
    command: Commands<Parsed>,
    pipeline: &ConfigPipeline,
    mut workspace: Option<&mut Workspace>,
    session: Option<&Session>,
    interactive: bool,
) -> Result<Resolved> {
    // The effective reset point of this invocation, if any ([RFD 038]).
    let config_reset = pipeline.config_reset();

    let ConversationLayer {
        handles,
        start_new,
        mut partial,
    } = match workspace.as_deref_mut() {
        Some(workspace) => resolve_conversation_layer(
            &command,
            pipeline,
            config_reset.is_some(),
            workspace,
            session,
            interactive,
        )?,
        None => ConversationLayer {
            handles: vec![],
            start_new: false,
            partial: pipeline.partial_without_conversation()?,
        },
    };

    // Phase 3: CLI flag overrides.
    let prompts = if interactive {
        ArgPrompts::new(Arc::new(TerminalPromptBackend))
    } else {
        ArgPrompts::default()
    };
    let command = command
        .settle(&partial, &prompts)
        .map_err(cli_config_error)?;
    partial = command
        .apply_cli_config(workspace.as_deref(), partial, None)
        .map_err(cli_config_error)?;

    // Consume default_id so it doesn't appear in the runtime config.
    partial.conversation.default_id.take();

    // Capture this invocation's final partial for the reset persistence
    // payload, before `build` consumes it.
    let post_partial = config_reset.as_ref().map(|_| partial.clone());

    log_load_diagnostics(&partial);
    let config = build(partial)?;

    // Assemble the reset point for conversation persistence ([RFD 038]): a
    // continuing conversation records the reset, and whatever this invocation
    // layered on top of it, into its event stream.
    //
    // Both layers resolve model aliases against the final config's flattened
    // alias map (built by `build` above) before capture: partials stored as
    // conversation config deltas must contain resolved model IDs (see
    // [`PartialAppConfig::resolve_model_aliases`]), because the stream's own
    // config resolution never resolves aliases.
    let config_reset = config_reset.map(|mut reset| {
        let aliases = &config.providers.llm.aliases;
        if let ConfigReset::Workspace(workspace) = &mut reset {
            workspace.resolve_model_aliases(aliases);
        }

        let mut post = post_partial.expect("captured when a reset point is present");
        post.resolve_model_aliases(aliases);

        ConfigResetEvents {
            post: Box::new(reset.state().delta(post)),
            reset,
        }
    });

    Ok(Resolved {
        command,
        config,
        handles,
        start_new,
        config_reset,
    })
}

/// The conversations a command asked for, and the configuration with the
/// conversation's own layer applied.
struct ConversationLayer {
    handles: Vec<ConversationHandle>,
    start_new: bool,
    partial: PartialAppConfig,
}

/// Resolve the conversations requested by `command` and apply the configuration
/// layer of the target conversation (steps 1 to 3 of [`resolve_config`]).
///
/// When `reset` is `true`, the conversation's configuration layer is skipped.
fn resolve_conversation_layer(
    command: &Commands<Parsed>,
    pipeline: &ConfigPipeline,
    reset: bool,
    workspace: &mut Workspace,
    session: Option<&Session>,
    interactive: bool,
) -> Result<ConversationLayer> {
    // Repair values for a stored conversation config that lost a required
    // field to schema drift. The files + env layer rather than
    // `partial_without_conversation`, so the repair does not depend on which
    // `--cfg` flags this invocation happened to carry: a transient override
    // would be written back into the conversation on its next save and stay
    // there. Set before anything reads a conversation.
    workspace.set_fallback_config(Arc::new(pipeline.base().clone()));

    // Extract `default_id`, a loading-time concern consumed here and not
    // propagated to the runtime config.
    let default_id = pipeline
        .partial_without_conversation()?
        .conversation
        .default_id
        .unwrap_or_default();

    let request = command.conversation_load_request();
    let outcome = resolve_request(
        &request,
        workspace,
        session,
        default_id,
        command.allows_new_from_picker(),
        interactive,
    )?;
    let handles = outcome.handles;

    // Phase 2: per-conversation layer.
    //
    // Skipped when this invocation contains a reset point: the reset discards
    // everything accumulated before it (including this layer), and resolving
    // the stream's current config can itself fail, which must not block the
    // reset (recovering from broken conversation config is a reset use case,
    // [RFD 038]).
    let config_handle = request.config_conversation.and_then(|idx| handles.get(idx));
    let partial = match config_handle {
        Some(handle) if !reset => {
            let (config, unsets) = load_conversation_layer(command, workspace, handle)?;
            pipeline.partial_with_conversation(config, &unsets)?
        }
        _ => pipeline.partial_without_conversation()?,
    };

    Ok(ConversationLayer {
        handles,
        start_new: outcome.start_new,
        partial,
    })
}

/// Load the configuration layer and explicitly cleared paths for the
/// conversation referenced by `handle`.
fn load_conversation_layer(
    command: &Commands<Parsed>,
    workspace: &mut Workspace,
    handle: &ConversationHandle,
) -> Result<(PartialAppConfig, Vec<String>)> {
    if let Err(error) = workspace.eager_load_conversation(handle) {
        tracing::warn!(error = ?error, "Failed to eager-load conversation.");
    }

    command
        .apply_conversation_config(workspace, PartialAppConfig::default(), handle)
        .map_err(|error| Error::CliConfig(error.to_string()))
}

/// A command settled against its configuration, and what it runs with.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The command, with every argument's meaning decided.
    pub(crate) command: Commands,

    /// The configuration the command runs with.
    pub(crate) config: AppConfig,

    /// The conversations the command asked for.
    pub(crate) handles: Vec<ConversationHandle>,

    /// Whether the user chose to start a new conversation from the picker.
    pub(crate) start_new: bool,

    /// The reset point this invocation records, if any.
    pub(crate) config_reset: Option<ConfigResetEvents>,
}

/// Load the base partial config from files and environment variables.
///
/// This produces the `files + inheritance + env` layer that serves as input to
/// [`ConfigPipeline`].
/// No `--cfg` args or per-conversation config.
///
/// `cwd` is the bootstrap-resolved invocation directory for the `.jp.toml`
/// chain ([`bootstrap::ExecutionContext::config_cwd`]): the launch cwd, or the
/// workspace root when JP operates on a workspace other than the launch cwd's
/// own (RFD 087).
///
/// See: <https://jp.computer/configuration>
pub(crate) fn load_base_partial(
    fs: Option<&FsStorageBackend>,
    cwd: &Utf8Path,
) -> Result<PartialAppConfig> {
    let partials = load_partial_configs_from_files(fs, cwd)?;
    let partial = load_partials_with_inheritance(partials)?;

    load_envs(partial).map_err(|error| Error::CliConfig(error.to_string()))
}

fn load_partial_configs_from_files(
    fs: Option<&FsStorageBackend>,
    cwd: &Utf8Path,
) -> Result<Vec<PartialAppConfig>> {
    let config_path = RelativePath::new("config.toml");
    let mut partials = vec![];

    // Load the user-global config file (see RFD D20).
    let home = env::home_dir().and_then(|p| Utf8PathBuf::from_path_buf(p).ok());
    if let Some(user_global_config) = user_global_config_dir(home.as_deref())
        .and_then(|p| load_partial_at_path(p.join("config.toml")).transpose())
        .transpose()?
    {
        partials.push(user_global_config);
    }

    // Load `$WORKSPACE_ROOT/.jp/config.{toml,json,yaml}`.
    if let Some(workspace_config) = fs
        .map(|f| f.root_with_path(config_path))
        .and_then(|p| load_partial_at_path(p).transpose())
        .transpose()?
    {
        partials.push(workspace_config);
    }

    // Load `$CWD/.jp.{toml,json,yaml}`, recursing up the directory tree until
    // either the root of the workspace, or filesystem is reached.
    let stop_at = Workspace::find_root(cwd.to_owned(), DEFAULT_STORAGE_DIR);
    if let Some(cwd_config) =
        load_partial_at_path_recursive(cwd.join(".jp.toml"), stop_at.as_deref())?
    {
        partials.push(cwd_config);
    }

    // Load `$XDG_DATA_HOME/jp/workspace/<name>-<id>/config.{toml,json,yaml}`.
    if let Some(user_workspace_config) = fs
        .and_then(|f| f.user_storage_with_path(config_path))
        .and_then(|p| load_partial_at_path(p).transpose())
        .transpose()?
    {
        partials.push(user_workspace_config);
    }

    Ok(partials)
}

#[cfg(feature = "dhat")]
fn run_dhat() -> dhat::Profiler {
    use std::path::PathBuf;

    std::process::Command::new(env!("CARGO"))
        .arg("locate-project")
        .arg("--workspace")
        .arg("--message-format=plain")
        .output()
        .ok()
        .and_then(|v| String::from_utf8(v.stdout).ok())
        .and_then(|v| PathBuf::from(v).parent().map(|v| v.join("tmp/profiling")))
        .and_then(|v| std::fs::create_dir_all(&v).ok().map(|()| v))
        .map(|v| v.join(format!("heap-{}.json", chrono::Utc::now().timestamp())))
        .map_or_else(dhat::Profiler::new_heap, |v| {
            dhat::Profiler::builder().file_name(v).build()
        })
}

#[cfg(test)]
#[path = "lib/tests.rs"]
mod tests;
