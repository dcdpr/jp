//! Host-side plugin message loop.
//!
//! Spawns the plugin binary, sends `init`, and relays workspace queries until
//! the plugin sends `exit` or the process terminates.

use std::{
    collections::{BTreeSet, HashMap, hash_map::Entry},
    fmt::Write as _,
    fs,
    io::{self, BufRead, BufReader, Write},
    pin::Pin,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, TimeDelta, Utc};
use jp_config::{
    AppConfig, PartialAppConfig,
    interrupt::{StreamingInterruptAction, ToolInterruptAction},
    plugins::PluginsConfig,
    util::{build, list_configs_in_load_path},
};
use jp_conversation::{ConversationId, ConversationStream, EventId, event::ChatRequest};
use jp_editor::{EditOutcome, EditRequest, EditorBackend};
use jp_inquire::{
    ReplyEditMode, ReplyOutcome,
    prompt::{PromptBackend, TerminalPromptBackend},
};
use jp_mcp::{ServiceLease, StartupSet};
use jp_plugin::{
    Manifest, PROTOCOL_VERSION,
    message::{
        CompactRequest, CompactedResponse, ComposeMode, ComposeOption, ComposeRequest,
        ComposeResponse, ConfigEntry, ConfigResponse, ConfigsResponse, ConversationSummary,
        ConversationsResponse, CreatedResponse, DescribeResponse, DoneResponse, DraftResponse,
        EditFilesRequest, EditedResponse, ErrorResponse, EventsResponse, HostToPlugin, InitMessage,
        InterruptAction as WireAction, InterruptRequest, LockState, LogMessage,
        OutputFormat as PluginOutputFormat, PathsInfo, PluginToHost, QueryCompleteResponse,
        QueryOutcome, QueryRequest, SetTitleRequest, WorkspaceInfo, WriteDraftRequest,
    },
    registry::{Registry, RegistryPlugin},
};
use jp_printer::{OutputFormat, Printer};
use jp_storage::backend::{FsStorageBackend, Projection};
use jp_task::task::{TitleGeneratorTask, TurnSummaries, TurnSummaryTask};
use jp_workspace::{
    ConversationHandle, ConversationLock, LockResult, Workspace, roots::root_key, session::Session,
};
use serde_json::{Map, Value};
use tokio::{
    sync::{
        mpsc::{self, error::TrySendError},
        oneshot,
    },
    task::{JoinHandle as TaskHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, trace, warn};

use super::{
    admission::{Official, admit, denial},
    approvals::ApprovalStore,
    compaction,
    discovery::{self, LocalPlugin},
    help, install, output,
    process_tree::ProcessTree,
    registry::{self, Refresh},
    roots::{InRoot, Roots, addressed_root},
    routing::{self, Route, RouteError},
};
use crate::{
    Ctx, KeyValueOrPath, cmd,
    cmd::query::{
        NewTitle, PendingStreamTrim, TurnEnding, TurnInputs,
        interrupt::{
            Delivery, InterruptAction, TurnInterruptSender, TurnInterrupts, reply_edit_mode,
        },
        last_request_id, resolve_new_title, turn_answer, turn_structured_data,
    },
    config_pipeline::{ConfigPipeline, config_search_roots},
    editor::{draft_query_text, draft_revision, report_editor_failure, write_draft_file},
    output::background_notice_sink,
};

/// Grace period for a stopped turn to finish before it is aborted.
const TURN_STOP_GRACE: Duration = Duration::from_secs(5);

/// Extra time in a plugin run's shutdown budget for reaping the child process
/// and draining its stderr.
const SHUTDOWN_MARGIN: Duration = Duration::from_secs(2);

/// Total shutdown budget for a plugin run with plugin exit timeout `grace`.
///
/// Combines the plugin's `grace`, [`TURN_STOP_GRACE`] for any running turns,
/// and [`SHUTDOWN_MARGIN`] for process cleanup.
fn shutdown_budget(grace: Duration) -> Duration {
    grace + TURN_STOP_GRACE + SHUTDOWN_MARGIN
}

/// Runs the prompts a plugin asks for.
///
/// Composition lives on this side of the protocol because the host owns both
/// ends of it: the plugin's stdin carries the protocol, so it has no terminal
/// to read keys from, and only the host knows which editor `Ctrl+X` opens.
///
/// Owns `Arc` handles rather than borrowing `Ctx`, so prompts can run on a
/// dedicated thread while the message loop borrows `Ctx` mutably.
#[derive(Clone)]
pub(crate) struct Composer {
    printer: Arc<Printer>,
    prompts: Arc<dyn PromptBackend>,
    editor: Option<Arc<dyn EditorBackend>>,
    edit_mode: ReplyEditMode,
    interactive: bool,
}

impl Composer {
    /// Collect what the request asks for, or nothing if the user declines.
    fn compose(&self, request: &ComposeRequest) -> ComposeResponse {
        let mut response = ComposeResponse {
            id: request.id.clone(),
            text: None,
            values: vec![],
        };

        if !self.interactive {
            debug!("Plugin asked to compose without a user to ask.");
            return response;
        }

        match &request.mode {
            ComposeMode::MultiSelect { options } => {
                response.values = self.ask_many(request, options);
            }
            _ => response.text = self.ask(request),
        }

        response
    }

    /// Pick any number of the offered options.
    fn ask_many(&self, request: &ComposeRequest, options: &[ComposeOption]) -> Vec<String> {
        if options.is_empty() {
            return vec![];
        }

        let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        let mut writer = self.printer.prompt_writer();
        #[expect(
            clippy::disallowed_types,
            reason = "T-21aem2e: not yet opened through jp_inquire"
        )]
        let mut prompt = inquire::MultiSelect::new(&request.message, labels);
        if let Some(help) = &request.help {
            prompt = prompt.with_help_message(help);
        }

        let Ok(chosen) = prompt.raw_prompt_with_writer(&mut writer) else {
            return vec![];
        };

        chosen
            .into_iter()
            .filter_map(|item| options.get(item.index).map(|o| o.value.clone()))
            .collect()
    }

    fn ask(&self, request: &ComposeRequest) -> Option<String> {
        match &request.mode {
            ComposeMode::Line { default } => {
                let mut writer = self.printer.prompt_writer();
                #[expect(
                    clippy::disallowed_types,
                    reason = "T-21aem2e: not yet opened through jp_inquire"
                )]
                let mut prompt = inquire::Text::new(&request.message);
                if let Some(default) = default {
                    prompt = prompt.with_initial_value(default);
                }
                if let Some(help) = &request.help {
                    prompt = prompt.with_help_message(help);
                }

                prompt.prompt_with_writer(&mut writer).ok()
            }
            // Answered by `ask_many`, which `compose` routes to first.
            ComposeMode::MultiSelect { .. } => None,
            ComposeMode::Buffer { initial_text } => {
                self.buffer(request, initial_text.as_deref().unwrap_or_default())
            }
            ComposeMode::Select { options, default } => {
                if options.is_empty() {
                    return None;
                }

                let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
                let start = default
                    .as_ref()
                    .and_then(|value| options.iter().position(|o| &o.value == value))
                    .unwrap_or(0);

                let mut writer = self.printer.prompt_writer();
                #[expect(
                    clippy::disallowed_types,
                    reason = "T-21aem2e: not yet opened through jp_inquire"
                )]
                let mut prompt =
                    inquire::Select::new(&request.message, labels).with_starting_cursor(start);
                if let Some(help) = &request.help {
                    prompt = prompt.with_help_message(help);
                }

                let chosen = prompt.raw_prompt_with_writer(&mut writer).ok()?;

                options.get(chosen.index).map(|o| o.value.clone())
            }
        }
    }

    /// Open the files a plugin names in the user's editor, and answer once it
    /// exits.
    ///
    /// Refused without a terminal, since an editor nobody closes blocks the
    /// plugin forever, and without a configured editor.
    /// Paths have to be absolute: the plugin and the editor need not share a
    /// working directory.
    fn edit_files(&self, request: &EditFilesRequest) -> HostToPlugin {
        let failed = |message: String| action_failed(request.id.clone(), "edit_files", message);

        if !self.interactive {
            return failed("there is no terminal to open an editor on".to_owned());
        }
        let Some(editor) = &self.editor else {
            return failed(
                "no editor is configured: set `editor.cmd`, or one of the `JP_EDITOR`, `VISUAL`, \
                 or `EDITOR` variables"
                    .to_owned(),
            );
        };
        if request.paths.is_empty() {
            return failed("no files to open".to_owned());
        }
        if let Some(path) = request.paths.iter().find(|path| path.is_relative()) {
            return failed(format!("`{path}` is not an absolute path"));
        }

        match editor.edit_file(EditRequest {
            paths: &request.paths,
            cwd: None,
        }) {
            Ok(outcome) => HostToPlugin::Edited(EditedResponse {
                id: request.id.clone(),
                saved: outcome == EditOutcome::Saved,
            }),
            Err(error) => failed(format!("failed to run the editor: {}", error_chain(&error))),
        }
    }

    /// The multi-line widget, looping so the editor escape returns to it.
    fn buffer(&self, request: &ComposeRequest, initial: &str) -> Option<String> {
        let mut buffer = initial.to_owned();

        loop {
            let outcome = self.prompts.inline_reply(
                request.message.as_str(),
                buffer.as_str(),
                self.edit_mode,
                self.editor.is_some(),
                request.help.as_deref(),
                Box::new(self.printer.owned_prompt_writer()),
            );

            match outcome {
                Ok(ReplyOutcome::Submit(text)) => return Some(text),
                Ok(ReplyOutcome::Cancelled | ReplyOutcome::Back { .. }) => return None,
                Ok(ReplyOutcome::OpenEditor { current_text }) => {
                    // Whatever was typed before `Ctrl+X` seeds the editor, and
                    // whatever comes back seeds the widget again.
                    buffer = current_text;
                    let Some(editor) = self.editor.as_ref() else {
                        continue;
                    };
                    match editor.edit_text(&buffer) {
                        Ok((EditOutcome::Saved, edited)) => buffer = edited,
                        Ok((EditOutcome::Cancelled, _)) => {}
                        Err(error) => report_editor_failure(
                            &self.printer,
                            &error,
                            "Continuing with the inline editor.",
                        ),
                    }
                }
                Err(error) => {
                    warn!(%error, "Inline composition failed.");
                    return None;
                }
            }
        }
    }
}

/// Where a plugin run reads and writes.
///
/// Grouped because they arrive together and are all optional paths: as separate
/// parameters, two of them could be transposed at the call site and nothing
/// would say so.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PluginPaths<'a> {
    /// The bootstrap-resolved working directory for the child (RFD 087).
    ///
    /// `Some` when JP operates on a workspace other than the launch cwd's own,
    /// `None` to inherit the process cwd.
    pub(crate) child_cwd: Option<&'a Utf8Path>,

    /// The workspace's storage directory.
    pub(crate) storage: Option<&'a Utf8Path>,

    /// The user-local storage directory for this workspace, when there is one.
    pub(crate) user_storage: Option<&'a Utf8Path>,
}

/// Build the `init` message sent to a newly started plugin.
///
/// `config` is the launch root's configuration, which also serves cached
/// `read_config` requests for the launch root.
fn init_message(
    name: &str,
    args: &[String],
    workspace: &Workspace,
    paths: PluginPaths<'_>,
    config: &RootConfig,
    log_level: u8,
    format: OutputFormat,
) -> Result<HostToPlugin, cmd::Error> {
    let options = config.config.plugins.command_options(name);

    let storage = paths.storage.ok_or("workspace has no storage configured")?;

    Ok(HostToPlugin::Init(Box::new(InitMessage {
        version: PROTOCOL_VERSION,
        workspace: WorkspaceInfo {
            root: workspace.root().to_owned(),
            root_key: root_key(workspace.root()),
            storage: storage.to_owned(),
            id: workspace.id().to_string(),
        },
        paths: well_known_paths(paths.user_storage),
        config: config.json.clone(),
        options,
        args: args.to_vec(),
        log_level,
        output_format: output_format(format),
        tool: None,
    })))
}

/// Cached configuration for one workspace root.
#[derive(Debug)]
struct RootConfig {
    /// Resolved configuration used by `list_configs` to inspect
    /// `config_load_paths`.
    config: Arc<AppConfig>,

    /// Serialized partial configuration returned in `init` and `read_config`.
    json: Value,
}

impl RootConfig {
    fn new(config: Arc<AppConfig>) -> Result<Self, String> {
        let json = serde_json::to_value(config.to_partial())
            .map_err(|e| format!("failed to serialize config: {e}"))?;

        Ok(Self { config, json })
    }
}

/// Open workspace roots and cached configurations tracked by the message loop.
struct HostRoots {
    /// Workspace roots opened by plugin requests.
    open: Roots,

    /// Cached configuration per root key.
    ///
    /// Starts with the launch root and populates other roots on first read.
    configs: HashMap<String, RootConfig>,
}

impl HostRoots {
    /// Initialize root state with the launch root in `ctx` and its startup
    /// `launch_config`.
    fn new(ctx: &Ctx, launch_config: RootConfig) -> Self {
        let open = Roots::new(ctx);

        Self {
            configs: HashMap::from([(open.launch_key().to_owned(), launch_config)]),
            open,
        }
    }

    /// Merge drop-time persist failures from opened non-launch roots into
    /// `result`.
    fn fold_persist_failures(&self, result: cmd::Output) -> cmd::Output {
        self.open
            .take_persist_failures()
            .into_iter()
            .fold(result, |result, failure| {
                cmd::fold_persist_failure(result, Some(failure))
            })
    }
}

/// Return the cached configuration for `key`, reloading from disk when `reload`
/// is true or when the root has not been read yet.
///
/// Requires `ctx` to hold the target root's state.
/// On load failure, any previously cached configuration remains intact so a
/// transiently invalid file only fails the single request.
fn root_config<'a>(
    configs: &'a mut HashMap<String, RootConfig>,
    key: &str,
    ctx: &Ctx,
    reload: bool,
) -> Result<&'a RootConfig, String> {
    let read = || {
        reload_config(
            &ctx.term.args.config,
            &ctx.workspace,
            ctx.fs_backend.as_deref(),
            ctx.exec.config_cwd(),
        )
    };

    match configs.entry(key.to_owned()) {
        Entry::Occupied(last) if !reload => Ok(last.into_mut()),
        Entry::Occupied(mut last) => {
            last.insert(read()?);
            Ok(last.into_mut())
        }
        Entry::Vacant(unread) => Ok(unread.insert(read()?)),
    }
}

/// Resolve a root's configuration from disk using the invocation's `--cfg`
/// `overrides`.
///
/// Omits any conversation layer because plugin-level configuration reads are
/// not scoped to a conversation.
fn reload_config(
    overrides: &[KeyValueOrPath],
    workspace: &Workspace,
    fs: Option<&FsStorageBackend>,
    cwd: &Utf8Path,
) -> Result<RootConfig, String> {
    resolve_request_config(overrides, workspace, fs, cwd, None)
        .map(Arc::new)
        .and_then(RootConfig::new)
}

/// A conversation's own configuration layer, and the paths it explicitly
/// clears.
type ConversationLayer = (PartialAppConfig, Vec<String>);

/// Resolve a configuration through the config pipeline, as a `jp` run does.
///
/// The files layer (every config file and its `extends` chain, plus the
/// environment) is read from disk, `conversation` is layered over it when
/// given, and `overrides` is applied on top.
/// A reset point in `overrides` discards the conversation's layer, as it does
/// for a `jp` run.
fn resolve_request_config(
    overrides: &[KeyValueOrPath],
    workspace: &Workspace,
    fs: Option<&FsStorageBackend>,
    cwd: &Utf8Path,
    conversation: Option<ConversationLayer>,
) -> Result<AppConfig, String> {
    let pipeline = ConfigPipeline::new(overrides, Some(workspace), fs, || {
        crate::load_base_partial(fs, cwd)
    })
    .map_err(|error| {
        format!(
            "failed to read the workspace configuration: {}",
            error_chain(&error)
        )
    })?;

    let conversation = conversation.filter(|_| pipeline.config_reset().is_none());
    let mut partial = match conversation {
        Some((config, unsets)) => pipeline.partial_with_conversation(config, &unsets),
        None => pipeline.partial_without_conversation(),
    }
    .map_err(|error| {
        format!(
            "failed to apply the configuration arguments: {}",
            error_chain(&error)
        )
    })?;

    // Consumed while resolving which conversation a command targets, so it is
    // not part of the configuration the run ended up with.
    partial.conversation.default_id.take();

    build(partial).map_err(|error| {
        format!(
            "the resolved configuration is invalid: {}",
            error_chain(&error)
        )
    })
}

/// Parse `--cfg` arguments supplied by a plugin request.
fn parse_cfg(cfg: &[String]) -> Result<Vec<KeyValueOrPath>, String> {
    cfg.iter()
        .map(|arg| arg.parse::<KeyValueOrPath>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("invalid configuration argument: {error}"))
}

/// Run a plugin binary, handling the full protocol lifecycle.
///
/// `binary` is the path to the plugin executable.
/// `args` are the remaining CLI arguments to forward.
pub(crate) async fn run_plugin(
    name: &str,
    binary: &Utf8Path,
    args: &[String],
    ctx: &mut Ctx,
) -> Result<(), cmd::Error> {
    let config = ctx.config();

    // Owned up front: each of these reads through `&self`, so holding one would
    // borrow all of `ctx` and leave the workspace unable to be borrowed mutably
    // for the mutations a plugin can ask for.
    let child_cwd = ctx.exec.child_cwd().map(ToOwned::to_owned);
    let storage = ctx.storage_path().map(ToOwned::to_owned);
    let user_storage = ctx.user_storage_path().map(ToOwned::to_owned);

    let paths = PluginPaths {
        child_cwd: child_cwd.as_deref(),
        storage: storage.as_deref(),
        user_storage: user_storage.as_deref(),
    };

    let launch_config = RootConfig::new(Arc::clone(&config))?;
    let init = init_message(
        name,
        args,
        &ctx.workspace,
        paths,
        &launch_config,
        ctx.term.args.verbose,
        ctx.printer.format(),
    )?;
    let mut roots = HostRoots::new(ctx, launch_config);

    let composer = Composer {
        printer: ctx.printer.clone(),
        prompts: Arc::new(TerminalPromptBackend),
        editor: crate::editor::build_editor_backend(&config.editor, &ctx.printer),
        // The configured mode, as every other inline reply in the CLI uses.
        edit_mode: reply_edit_mode(config.editor.inline.edit_mode),
        interactive: ctx.term.interactive,
    };

    let grace = config.plugins.command.shutdown_timeout(name);

    // Claim a shutdown budget so `until_shutdown` does not drop `run_plugin`
    // before the plugin and its delegated turns have had time to stop.
    let _shutdown_budget = ctx.shutdown_budgets.claim(shutdown_budget(grace));

    let PluginProcess {
        mut child,
        tree,
        stdin,
        stdout,
        stderr_handle,
    } = spawn_plugin(binary, paths.child_cwd)?;

    // Shutdown thread: sends `Shutdown` directly to the plugin's stdin when
    // an interrupt or a graceful shutdown request arrives. After the grace
    // period, kills the plugin's process tree.
    //
    // The guard drops when this function returns; the thread then sees the
    // notification channel close and exits.
    let (_interrupt_guard, mut interrupt_rx) = ctx.signals.push_handler();
    let shutdown_token = ctx.signals.shutdown_token();
    let shutdown_sent = Arc::new(AtomicBool::new(false));
    let shutdown_writer = stdin.clone();
    let shutdown_flag = shutdown_sent.clone();
    let shutdown_tree = Arc::clone(&tree);
    let shutdown_handle = thread::spawn(move || {
        let interrupted = futures::executor::block_on(async {
            tokio::select! {
                // Asking the plugin to shut down acts on the press, so it
                // leaves the escalation ladder; a further press then reaches
                // the router with a fresh count.
                notified = interrupt_rx.recv() => notified.is_some_and(|notice| {
                    notice.handled();
                    true
                }),
                () = shutdown_token.cancelled() => true,
            }
        });

        // The plugin run completed and deregistered its handler.
        if !interrupted {
            return;
        }

        stop_plugin(&shutdown_writer, &shutdown_flag, &shutdown_tree, grace);
    });

    // Read on a thread of its own, so a turn awaiting the provider cannot stop
    // the host from noticing what the plugin says next.
    let (mut requests, reader_thread) = spawn_reader(stdout);

    // Turns a plugin asked for, still running. A turn outlives the request that
    // started it, and the plugin can exit while one is in flight, so they are
    // awaited below rather than left for the runtime to drop half-finished.
    let mut turns = JoinSet::new();
    let running = RunningTurns::default();
    let (late, mut arrivals) = LateWrites::new();

    // Part of the result rather than returned early: a plugin that exits
    // before reading `init` fails this write, and what it started still has to
    // be stopped by the cleanup below.
    let result = match send_init(&stdin, &init) {
        Ok(()) => {
            message_loop(
                &mut requests,
                &stdin,
                ctx,
                &mut roots,
                &shutdown_sent,
                &composer,
                &mut turns,
                &running,
                &late,
                &mut arrivals,
            )
            .await
        }
        Err(error) => Err(error),
    };

    // A plugin that asked a question the host answered with an error is still
    // waiting for the reply. Nothing here closes its stdin — this scope holds a
    // handle and so does the shutdown thread — so waiting on it without saying
    // anything first is a wait for a process that has no reason to exit, and the
    // error above never reaches the caller.
    //
    // At most a second: unlike an interrupt, there is no work in flight worth
    // letting finish.
    if result.is_err() {
        let grace = grace.min(Duration::from_secs(1));
        stop_plugin(&stdin, &shutdown_sent, &tree, grace);
    }

    // After the plugin is dealt with, before the child is reaped: a turn writes
    // its reply to a process that has to still be there to read it.
    let shutdown = ctx.signals.shutdown_token();
    finish_turns(&mut turns, &running, &shutdown, TURN_STOP_GRACE).await;

    // Always clean up, even on error. What the plugin started and left running
    // goes with it, whether or not the plugin had to be killed: a worker holding
    // the plugin's stderr would otherwise keep the join below waiting.
    tree.finish(&mut child);

    // Bounded, because the pipe closes when its last holder does, not when the
    // plugin does. A descendant that left the plugin's process group survives
    // the kill and would otherwise keep `jp` from exiting for as long as it
    // runs.
    if !join_within(stderr_handle, Duration::from_secs(1)) {
        debug!("Plugin stderr is still held open by a descendant; not waiting for it.");
    }
    drop(reader_thread);
    drop(shutdown_handle);

    // All non-launch roots are idle after the message loop exits, so fold any
    // persist failures they recorded.
    roots.fold_persist_failures(result)
}

/// Wait for delegated turns to finish.
///
/// Waits indefinitely while no shutdown is requested.
/// When `shutdown` is cancelled, sends a stop request to all running turns so
/// each can persist its partial state, and aborts any turn still running after
/// `grace` (dropping its task and releasing its conversation lock).
async fn finish_turns(
    turns: &mut JoinSet<()>,
    running: &RunningTurns,
    shutdown: &CancellationToken,
    grace: Duration,
) {
    loop {
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            joined = turns.join_next() => if joined.is_none() {
                return;
            },
        }
    }

    running.stop_all();

    let ended = async { while turns.join_next().await.is_some() {} };
    if tokio::time::timeout(grace, ended).await.is_err() {
        warn!(
            turns = turns.len(),
            "Turns were still running after being asked to stop; aborting them."
        );
        turns.shutdown().await;
    }
}

/// Send the plugin its `init` message.
fn send_init(stdin: &Mutex<ChildStdin>, init: &HostToPlugin) -> Result<(), cmd::Error> {
    let mut writer = stdin.lock().expect("stdin lock poisoned");
    write_message(&mut *writer, init)
        .map_err(|e| cmd::Error::from(format!("failed to send init: {e}")))
}

/// A spawned plugin process and its wired-up pipes.
struct PluginProcess {
    child: Child,

    /// The plugin and everything it starts.
    ///
    /// Shared, because the shutdown thread terminates it as well as the run.
    tree: Arc<ProcessTree>,

    /// Shared, because the shutdown thread writes to it as well as the message
    /// loop.
    stdin: Arc<Mutex<ChildStdin>>,
    stdout: ChildStdout,

    /// Joins when the plugin's stderr closes.
    stderr_handle: thread::JoinHandle<()>,
}

/// Spawn the plugin, wiring its three pipes.
///
/// Its stderr is forwarded to tracing from a thread, so a plugin that logs
/// heavily cannot fill the pipe and block on a write nobody is draining.
fn spawn_plugin(
    binary: &Utf8Path,
    child_cwd: Option<&Utf8Path>,
) -> Result<PluginProcess, cmd::Error> {
    debug!(%binary, "Spawning plugin.");

    let mut cmd = Command::new(binary);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // The root-as-working-directory invariant (RFD 087): when JP operates on
    // a workspace other than the launch cwd's own, plugins run as if launched
    // from the selected workspace root.
    if let Some(cwd) = child_cwd {
        cmd.current_dir(cwd);
    }

    // Prevent the child from receiving SIGINT/SIGTERM directly. The host
    // sends `Shutdown` over the protocol instead, giving the plugin a
    // chance to exit gracefully.
    //
    // The group is also what `ProcessTree` kills: the child leads it, and
    // everything it starts joins it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }

    // Started suspended, so it cannot start anything before `ProcessTree`
    // has put it in a job: a process created before the assignment would not
    // be in the job, and would survive killing it.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        use windows_sys::Win32::System::Threading::CREATE_SUSPENDED;
        cmd.creation_flags(CREATE_SUSPENDED);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| cmd::Error::from(format!("failed to spawn plugin: {e}")))?;
    let tree = Arc::new(ProcessTree::new(&child));

    // Resumed whether or not it made it into the job: a plugin left suspended
    // never answers `init`, and the host would wait on it forever.
    #[cfg(windows)]
    {
        use super::process_tree::resume_suspended;

        if let Err(error) = resume_suspended(child.id()) {
            drop(child.kill());
            drop(child.wait());
            return Err(cmd::Error::from(format!("failed to start plugin: {error}")));
        }
    }

    let child_stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");

    let stderr_handle = thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            match line {
                Ok(line) => trace!(target: "plugin::stderr", "{}", line),
                Err(e) => {
                    warn!("Error reading plugin stderr: {e}");
                    break;
                }
            }
        }
    });

    Ok(PluginProcess {
        child,
        tree,
        stdin: Arc::new(Mutex::new(child_stdin)),
        stdout,
        stderr_handle,
    })
}

/// Ask a plugin to stop, and make sure it and everything it started does.
///
/// Sends `Shutdown` over the protocol, gives the plugin `grace` to act on it,
/// and then kills its process tree: the plugin itself if it did not exit, and
/// whatever it started either way.
/// `sent` records the request having been made, so the two callers don't both
/// make it.
/// It does not record the request arriving: a write to a plugin that has
/// already exited fails, and the flag is raised either way.
///
/// Killing rather than closing stdin: the handle is shared, so no single holder
/// can produce the EOF that would let a reading plugin notice on its own.
fn stop_plugin(stdin: &Mutex<impl Write>, sent: &AtomicBool, tree: &ProcessTree, grace: Duration) {
    if !sent.swap(true, Ordering::AcqRel)
        && let Ok(mut writer) = stdin.lock()
    {
        drop(write_message(&mut *writer, &HostToPlugin::Shutdown));
    }

    // Polled in short intervals, so a plugin that goes quietly doesn't hold up
    // cleanup for the whole grace period.
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        if !is_process_alive(tree.pid()) {
            break;
        }
    }

    tree.terminate();
}

/// Wait up to `limit` for a thread to finish, leaving it running if it doesn't.
///
/// Returns whether it finished.
fn join_within(handle: JoinHandle<()>, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }

    drop(handle.join());
    true
}

/// The host's output format, in the protocol's vocabulary.
///
/// Two enums rather than one shared type: the protocol should not depend on a
/// particular renderer, so it carries its own.
fn output_format(format: OutputFormat) -> PluginOutputFormat {
    match format {
        OutputFormat::Text => PluginOutputFormat::Text,
        OutputFormat::TextPretty => PluginOutputFormat::TextPretty,
        OutputFormat::Json => PluginOutputFormat::Json,
        OutputFormat::JsonPretty => PluginOutputFormat::JsonPretty,
    }
}

/// The JP directories a plugin is told about, so it needs no platform logic of
/// its own.
pub(crate) fn well_known_paths(user_storage_path: Option<&Utf8Path>) -> PathsInfo {
    let home = std::env::home_dir().and_then(|p| camino::Utf8PathBuf::from_path_buf(p).ok());

    PathsInfo {
        user_data: jp_workspace::user_data_dir().ok(),
        user_config: jp_config::fs::user_global_config_dir(home.as_deref()),
        user_workspace: user_storage_path.map(ToOwned::to_owned),
    }
}

/// Read plugin messages on a dedicated thread, forwarding each line.
///
/// The channel closes when the plugin's stdout does, which ends the message
/// loop.
/// A full channel blocks the reader rather than dropping messages: the plugin
/// is waiting on replies to most of what it sends, so losing one would hang it.
fn spawn_reader(
    stdout: impl std::io::Read + Send + 'static,
) -> (mpsc::Receiver<String>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(64);

    let handle = thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if tx.blocking_send(line).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    warn!(%error, "Error reading from plugin.");
                    break;
                }
            }
        }
    });

    (rx, handle)
}

/// The main message loop: reads plugin requests and sends responses.
///
/// Async because a `query` runs a turn, which takes as long as the assistant
/// needs.
/// The turn goes to a task of its own, and this keeps answering reads while it
/// runs.
async fn message_loop(
    requests: &mut mpsc::Receiver<String>,
    stdin: &Arc<Mutex<ChildStdin>>,
    ctx: &mut Ctx,
    roots: &mut HostRoots,
    shutdown_sent: &AtomicBool,
    composer: &Composer,
    turns: &mut JoinSet<()>,
    running: &RunningTurns,
    late: &LateWrites,
    arrivals: &mut mpsc::UnboundedReceiver<RootArrival>,
) -> Result<(), cmd::Error> {
    let HostRoots { open, configs } = roots;

    loop {
        let line = tokio::select! {
            line = requests.recv() => match line {
                Some(line) => line,
                None => break,
            },

            // Handled here because acquiring a conversation lock requires the
            // target root's `Workspace`, owned by this loop.
            Some(arrived) = arrivals.recv() => {
                late.store(open, ctx, arrived);
                continue;
            }
        };

        if line.trim().is_empty() {
            continue;
        }

        let msg: PluginToHost = serde_json::from_str(&line)
            .map_err(|e| cmd::Error::from(format!("invalid plugin message: {e}: {line}")))?;

        trace!(?msg, "Received plugin message.");

        // Handled before entering a root because `list_roots` reads the
        // workspace roots registry from the launch root.
        if let PluginToHost::ListRoots(request) = &msg {
            answer(
                stdin,
                &open.list(ctx, request.id.clone()),
                "a roots request",
            )?;
            continue;
        }

        // Swap the target root into `ctx` for the duration of this message.
        // Reject missing or non-live keys instead of falling back to the launch
        // root.
        let mut in_root = match addressed_root(&msg) {
            None => InRoot::launch(ctx),
            Some((request, key)) => match open.enter(ctx, key) {
                Ok(in_root) => in_root,
                Err(message) => {
                    let id = msg.id().map(ToOwned::to_owned);
                    answer(stdin, &action_failed(id, request, message), "a request")?;
                    continue;
                }
            },
        };

        let answered = answer_message(
            msg,
            &mut in_root,
            configs,
            stdin,
            composer,
            turns,
            running,
            late,
        );
        if answered.await? == Flow::Stop {
            return Ok(());
        }
    }

    // Plugin's stdout closed without an `exit` message. A shutdown request makes
    // that expected: the child exited rather than answering.
    //
    // The flag records the request being made rather than delivered, so a plugin
    // that had already exited when the request was written reaches here too, and
    // its exit is reported as clean rather than unexpected.
    if shutdown_sent.load(Ordering::Acquire) {
        debug!("Plugin exited after shutdown.");
        return Ok(());
    }

    error!("Plugin exited without sending exit message.");
    Err(cmd::Error::from((
        1u8,
        "plugin exited unexpectedly without sending exit message",
    )))
}

/// Handle one message from the plugin with `ctx` set to the message's target
/// root.
async fn answer_message(
    msg: PluginToHost,
    ctx: &mut Ctx,
    configs: &mut HashMap<String, RootConfig>,
    stdin: &Arc<Mutex<ChildStdin>>,
    composer: &Composer,
    turns: &mut JoinSet<()>,
    running: &RunningTurns,
    late: &LateWrites,
) -> Result<Flow, cmd::Error> {
    // These block for as long as a person or a provider takes, so they
    // run before the lock is taken: the shutdown thread needs that same
    // lock to deliver `Shutdown` if the user interrupts partway.
    match msg {
        PluginToHost::Compose(request) => {
            let shutdown = ctx.signals.shutdown_token();
            answer_compose(composer, request, stdin, &shutdown).await?;
        }

        PluginToHost::EditFiles(request) => {
            answer(stdin, &composer.edit_files(&request), "an edit request")?;
        }

        PluginToHost::Query(request) => {
            // `None` means the turn is running and will answer for itself.
            if let Some(response) = run_query(ctx, request, stdin, turns, running, late).await {
                answer(stdin, &response, "a query")?;
            }
        }

        // Written through the printer, which the context holds and
        // `handle_request` does not.
        PluginToHost::Print(print) => {
            output::print(&ctx.printer, &print, &ctx.config().style.markdown);
        }

        // `None` means the compaction is running and will answer for itself.
        PluginToHost::Compact(request) => {
            if let Some(response) = run_compact(ctx, request, stdin, turns) {
                answer(stdin, &response, "a compact request")?;
            }
        }

        PluginToHost::Interrupt(request) => answer_interrupt(request, running, stdin, turns),

        msg => return answer_sync_message(msg, ctx, configs, stdin),
    }

    Ok(Flow::Continue)
}

/// Queue an interrupt for the target conversation's turn and reply once the
/// turn handles it.
///
/// Waiting runs in a separate task so the message loop stays unblocked.
fn answer_interrupt(
    request: InterruptRequest,
    running: &RunningTurns,
    stdin: &Arc<Mutex<ChildStdin>>,
    turns: &mut JoinSet<()>,
) {
    let Some(answered) = handle_interrupt(request, running) else {
        return;
    };

    let stdin = Arc::clone(stdin);
    turns.spawn(async move {
        let response = answered.await;

        // A writer that panicked mid-message leaves the lock poisoned. The pipe
        // itself is still usable, and the plugin is waiting on this reply.
        let mut writer = stdin.lock().unwrap_or_else(PoisonError::into_inner);
        drop(write_message(&mut *writer, &response));
    });
}

/// Handle a synchronous plugin message that neither prompts the user nor calls
/// an LLM provider.
fn answer_sync_message(
    msg: PluginToHost,
    ctx: &mut Ctx,
    configs: &mut HashMap<String, RootConfig>,
    stdin: &Mutex<ChildStdin>,
) -> Result<Flow, cmd::Error> {
    // Handled here because loading per-root configuration requires `ctx`, which
    // `handle_request` does not take.
    let response = match msg {
        PluginToHost::ReadConfig(request) => {
            match root_config(configs, &request.root_key, ctx, request.reload) {
                Ok(config) => handle_read_config(&config.json, request.path, request.id),
                Err(message) => action_failed(request.id, "read_config", message),
            }
        }

        PluginToHost::ListConfigs(request) => {
            match root_config(configs, &request.root_key, ctx, false) {
                Ok(config) => handle_list_configs(
                    &config.config,
                    &ctx.workspace,
                    ctx.fs_backend.as_deref(),
                    request.id,
                ),
                Err(message) => action_failed(request.id, "list_configs", message),
            }
        }

        msg => {
            let fs_backend = ctx.fs_backend.clone();
            let session = ctx.session.clone();

            // A writer that panicked mid-message leaves the lock poisoned. The
            // pipe itself is still usable.
            let mut writer = stdin.lock().unwrap_or_else(PoisonError::into_inner);

            return handle_request(
                msg,
                &mut *writer,
                &mut ctx.workspace,
                session.as_ref(),
                fs_backend.as_deref(),
            );
        }
    };

    answer(stdin, &response, "a configuration request")?;
    Ok(Flow::Continue)
}

/// Answer a plugin's `compose` request, unless a graceful shutdown is requested
/// while its prompt is open.
async fn answer_compose(
    composer: &Composer,
    request: ComposeRequest,
    stdin: &Mutex<ChildStdin>,
    shutdown: &CancellationToken,
) -> Result<(), cmd::Error> {
    let Some(response) = compose(composer, request, shutdown).await else {
        return Ok(());
    };

    answer(
        stdin,
        &HostToPlugin::Composed(response),
        "a compose request",
    )
}

/// Run a plugin's `compose` prompt on a dedicated thread, returning `None` if
/// `shutdown` is cancelled first.
///
/// Running the prompt on its own thread keeps the message loop free to observe
/// shutdown requests even when the prompt blocks in `inquire` waiting for a
/// keystroke.
/// If shutdown is requested while the prompt is open, the thread is left behind
/// and no response is sent to the plugin.
async fn compose(
    composer: &Composer,
    request: ComposeRequest,
    shutdown: &CancellationToken,
) -> Option<ComposeResponse> {
    let declined = ComposeResponse {
        id: request.id.clone(),
        text: None,
        values: vec![],
    };

    let (answered, answer) = oneshot::channel();
    let composer = composer.clone();
    thread::spawn(move || drop(answered.send(composer.compose(&request))));

    tokio::select! {
        response = answer => Some(response.unwrap_or(declined)),
        () = shutdown.cancelled() => None,
    }
}

/// Write one answer to the plugin; `what` names the request it answers.
fn answer(
    stdin: &Mutex<ChildStdin>,
    response: &HostToPlugin,
    what: &str,
) -> Result<(), cmd::Error> {
    let mut writer = stdin.lock().expect("stdin lock poisoned");
    write_message(&mut *writer, response)
        .map_err(|e| cmd::Error::from(format!("failed to answer {what}: {e}")))
}

/// Run a turn on the plugin's behalf.
///
/// The turn is the same one `jp query` runs: it locks the conversation, calls
/// the provider, executes tools, and persists the events.
///
/// `None` means the turn is under way and will send its own reply, correlated
/// by the request's id.
/// Anything returned is a failure that happened before the turn started.
#[expect(clippy::too_many_lines)]
async fn run_query(
    ctx: &mut Ctx,
    request: QueryRequest,
    stdin: &Arc<Mutex<ChildStdin>>,
    turns: &mut JoinSet<()>,
    running: &RunningTurns,
    late: &LateWrites,
) -> Option<HostToPlugin> {
    let reply_id = request.id.clone();
    let failed = |message: String| Some(query_error(reply_id.clone(), message));

    if request.content.trim().is_empty() {
        return failed("query content is empty".to_owned());
    }

    let expires_at = match query_expiry(&request, ctx.now()) {
        Ok(expires_at) => expires_at,
        Err(error) => return failed(error),
    };

    let new = request.new;
    let lock = match lock_for_query(ctx, &request, expires_at) {
        Ok(lock) => lock,
        Err(error) => return failed(error),
    };

    // Registered before the turn is spawned, not inside it: the message loop is
    // serial, so a plugin that sends `query` and then `interrupt` has the second
    // dispatched while the task may not have started. A handler registered by
    // the task itself would not exist yet, and the stop request would be
    // reported as reaching nothing.
    let turn_interrupt = ctx.signals.turn_interrupt();

    // Read from the lock, not the request: a new conversation was named by the
    // host, and the plugin has no other way to learn its id.
    let conversation = lock.id().to_string();

    // Answered as soon as the conversation exists, before anything that can
    // fail: a caller that only needs somewhere to send the user cannot wait
    // minutes to find out where that is, and a failure after this point leaves a
    // conversation on disk that the caller can only read, retry or archive if it
    // knows the id.
    if new {
        let mut writer = stdin.lock().expect("stdin lock poisoned");
        drop(write_message(
            &mut *writer,
            &HostToPlugin::Created(CreatedResponse {
                id: reply_id.clone(),
                conversation: conversation.clone(),
            }),
        ));
    }

    // The turn runs under the conversation's own config, not the host's.
    //
    // A host resolved its config once at startup with no conversation in view, so
    // its persona, skills and enabled tools are whatever the bare workspace has.
    // The conversation carries all of that in its stored deltas, and running a
    // turn under anything else silently answers with the wrong model and no
    // tools.
    //
    // A conversation this request created already merged the named configurations
    // into its base, so naming them again here would layer them twice.
    let layered = if new { &[] } else { request.cfg.as_slice() };
    let config = match conversation_config(ctx, &lock, layered) {
        Ok(config) => Arc::new(config),
        Err(error) => return failed(error),
    };

    debug!(
        conversation = %lock.id(),
        model = ?config.assistant.model.id.resolved().ok().map(ToString::to_string),
        "Running a delegated query.",
    );

    let chat_request = ChatRequest {
        content: request.content,
        author: config.user.name.clone(),
        schema: request.schema,
        resources: vec![],
    };
    let schema = chat_request.schema.clone();

    // Registered before the turn starts, so an interrupt that arrives while it
    // is still being prepared is delivered rather than refused as "no turn is
    // running".
    let interrupts = running.register(lock.id());

    // Swapped around collecting only, because that is the part that reads the
    // context. The turn itself carries the config it was given.
    let host_config = ctx.swap_config(Arc::clone(&config));
    let prepared = lease_and_prepare_turn(
        ctx,
        Arc::clone(&config),
        &lock,
        chat_request.clone(),
        interrupts,
    )
    .await;
    ctx.swap_config(host_config);

    let (inputs, stream, mcp_lease) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            running.finished(lock.id());
            return failed(error.to_string());
        }
    };

    let title = resolve_title(&config, &lock, &stream, &chat_request)
        .map(|task| -> TitleFuture { Box::pin(generate_title(task, lock.id())) });

    let summaries = start_turn_summaries(&config, &lock, &stream, ctx.workspace.persists());

    // The last request before this query, to tell its turn from earlier ones.
    let before = lock.with_events(last_request_id);

    // Hand the turn to its own task. It owns everything it needs and the lock owns
    // itself, so nothing here is borrowed for the minutes a turn can take, which
    // is what keeps the message loop answering reads while it runs.
    let stdin = Arc::clone(stdin);
    let running = running.clone();
    let late = late.clone();
    let root_key = request.root_key;

    turns.spawn(async move {
        let id = lock.id();

        // Alongside the turn rather than after it: the two are independent
        // requests, and whoever is looking at a list of conversations wants a
        // name for this one long before the answer arrives.
        let (outcome, outstanding) = Box::pin(beside_title(
            inputs.run(&lock, turn_interrupt),
            title,
            |title| write_title(&lock, title),
        ))
        .await;

        // Reported through tracing rather than to the terminal. These are facts
        // about the host, not content: the turn's output belongs to the
        // conversation, which is where whoever asked for it is reading.
        let reply = match outcome {
            Ok(ending) => {
                info!(%conversation, ?ending, "A delegated turn ended.");
                let (outcome, before, schema) =
                    (query_outcome(ending), before.as_ref(), schema.as_ref());
                lock.with_events(|events| {
                    completed(reply_id, conversation, outcome, events, before, schema)
                })
            }
            Err(error) => {
                // The full chain, not the outermost label: `cmd::Error` renders as
                // "LLM error" and everything that matters hangs off its sources.
                let detail = error_chain(&error);
                warn!(%conversation, %detail, "A delegated turn failed.");
                query_error(reply_id, detail)
            }
        };

        settle_summaries(summaries, &lock, &late, &root_key).await;

        // Stop the root's MCP servers if no other turn in this root holds a
        // lease.
        mcp_lease.release().await;

        // Both before the answer goes out, because the answer is what a client
        // waits on before sending its next request. Reporting the turn as
        // finished while it still held the conversation would have that request
        // refused as already-locked, and an interrupt aimed at a turn that has
        // stopped reading would be queued only to be refused a moment later.
        running.finished(id);
        late.release(lock);

        {
            let mut writer = stdin.lock().expect("stdin lock poisoned");
            drop(write_message(&mut *writer, &reply));
        }

        // Not awaited here: this task is joined before the host exits, and a
        // slow title model is no reason to hold that up.
        if let Some(title) = outstanding {
            late.follow_title(root_key, id, title);
        }
    });

    None
}

/// Take exclusive hold of the conversation a query names, creating it if asked.
///
/// The lock comes before anything else a turn needs: it is the turn's proof of
/// exclusive access, and it owns what it needs, which is what lets the turn run
/// away from the message loop.
fn lock_for_query(
    ctx: &mut Ctx,
    request: &QueryRequest,
    expires_at: Option<DateTime<Utc>>,
) -> Result<ConversationLock, String> {
    if request.new {
        // Resolved before the conversation exists, so a name that does not resolve
        // leaves nothing behind to clean up.
        let config = new_conversation_config(ctx, &request.cfg)?;

        let conversation = jp_conversation::Conversation {
            title: request.title.clone().filter(|t| !t.trim().is_empty()),
            expires_at,
            ..jp_conversation::Conversation::default()
        };

        // `start_local` keeps a conversation out of the workspace tree, so it is
        // never committed. The protocol has no per-request override, so the
        // configured value is the whole answer here.
        let projection = if config.conversation.start_local {
            Projection::LocalOnly
        } else {
            Projection::Projected
        };

        return ctx
            .workspace
            .create_and_lock_conversation_with_projection(
                conversation,
                config,
                ctx.session.as_ref(),
                projection,
            )
            .map_err(|error| format!("failed to create the conversation: {error}"));
    }

    lock_existing(ctx, &request.conversation)
}

/// Take exclusive hold of an existing conversation, failing rather than waiting
/// when something else holds it.
///
/// A conversation missing from the conversation index is looked up again after
/// the index is re-read from the store.
fn lock_existing(ctx: &mut Ctx, conversation: &str) -> Result<ConversationLock, String> {
    let id = parse_conversation_id(conversation)?;

    let handle = find_conversation(&mut ctx.workspace, &id)
        .map_err(|error| format!("conversation {conversation}: {error}"))?;

    match ctx
        .workspace
        .lock_conversation(handle, ctx.session.as_ref())
    {
        Ok(LockResult::Acquired(lock)) => Ok(lock),
        Ok(LockResult::AlreadyLocked(_)) => {
            Err("another process is working on this conversation".to_owned())
        }
        Err(error) => Err(format!("failed to lock the conversation: {error}")),
    }
}

/// When the conversation a query creates expires, if it asked to be temporary.
///
/// An existing conversation keeps the expiry it has, so asking for one without
/// `new` is refused rather than ignored.
fn query_expiry(
    request: &QueryRequest,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, String> {
    let Some(expires_in) = request.expires_in.as_deref() else {
        return Ok(None);
    };

    if !request.new {
        return Err("`expires_in` applies only to a conversation the query creates".to_owned());
    }

    let invalid = |reason: String| format!("invalid `expires_in` {expires_in:?}: {reason}");

    let duration =
        humantime::parse_duration(expires_in).map_err(|error| invalid(error.to_string()))?;
    let duration = TimeDelta::from_std(duration).map_err(|error| invalid(error.to_string()))?;

    now.checked_add_signed(duration)
        .map(Some)
        .ok_or_else(|| invalid("out of range".to_owned()))
}

fn query_outcome(ending: TurnEnding) -> QueryOutcome {
    match ending {
        TurnEnding::Finished => QueryOutcome::Finished,
        TurnEnding::Stopped => QueryOutcome::Stopped,
        TurnEnding::Aborted => QueryOutcome::Aborted,
    }
}

/// Build the protocol response for a delegated turn that ended without a
/// runtime error.
///
/// Carries the last message text of the turn started after `before` (the last
/// request ID prior to this query) as its answer.
/// When `schema` is set, also extracts the structured response from that turn,
/// or returns an error response if the turn produced no structured data.
fn completed(
    id: Option<String>,
    conversation: String,
    outcome: QueryOutcome,
    events: &ConversationStream,
    before: Option<&EventId>,
    schema: Option<&Map<String, Value>>,
) -> HostToPlugin {
    let answer = turn_answer(events, before);
    if schema.is_none() {
        return HostToPlugin::QueryComplete(QueryCompleteResponse {
            id,
            conversation,
            outcome,
            data: None,
            answer,
        });
    }

    match turn_structured_data(events, before, schema) {
        Ok(data) => HostToPlugin::QueryComplete(QueryCompleteResponse {
            id,
            conversation,
            outcome,
            data: Some(data),
            answer,
        }),
        Err(error) => query_error(id, format!("conversation {conversation}: {error}")),
    }
}

/// Resolve the configuration for an existing conversation's next turn by
/// layering the conversation's config over freshly read config files and
/// applying `cfg` on top, matching `jp query`.
fn conversation_config(
    ctx: &Ctx,
    lock: &ConversationLock,
    cfg: &[String],
) -> Result<AppConfig, String> {
    let events = lock.events();
    let layer = events
        .config()
        .and_then(|config| Ok((config.to_partial(), events.config_unsets()?)))
        .map_err(|error| format!("the conversation's config is invalid: {error}"))?;

    resolve_request_config(
        &parse_cfg(cfg)?,
        &ctx.workspace,
        ctx.fs_backend.as_deref(),
        ctx.exec.config_cwd(),
        Some(layer),
    )
}

/// The configuration a conversation created by a query starts from.
///
/// The files layer read fresh, with the named configurations on top.
/// A host that stays up for hours should start a conversation from the
/// configuration as it is now, not as it was when the process booted.
fn new_conversation_config(ctx: &Ctx, cfg: &[String]) -> Result<Arc<AppConfig>, String> {
    resolve_request_config(
        &parse_cfg(cfg)?,
        &ctx.workspace,
        ctx.fs_backend.as_deref(),
        ctx.exec.config_cwd(),
        None,
    )
    .map(Arc::new)
}

/// Lease the MCP servers needed for the turn and prepare its [`TurnInputs`].
///
/// `ctx` must hold the target root's state and the turn's resolved `config`.
/// MCP servers start asynchronously; [`TurnInputs::run`] awaits their startup
/// on the turn's task.
/// The caller must release the returned [`ServiceLease`] when the turn ends.
async fn lease_and_prepare_turn(
    ctx: &mut Ctx,
    config: Arc<AppConfig>,
    lock: &ConversationLock,
    chat_request: ChatRequest,
    interrupts: TurnInterrupts,
) -> Result<(TurnInputs, ConversationStream, ServiceLease), cmd::Error> {
    // Sync the client's server definitions with this turn's config so providers
    // added after startup are known.
    ctx.mcp_client
        .set_servers(config.providers.mcp.clone().into_map())
        .await;

    // Acquire a shared lease rather than pruning unused servers, since another
    // concurrent turn in this root may still be using them.
    let forced_tool = config.assistant.tool_choice.function_name();
    let (mcp_servers, mcp_lease) = ctx.lease_active_mcp_servers(forced_tool).await?;

    match prepare_turn(ctx, config, lock, chat_request, interrupts, mcp_servers).await {
        Ok((inputs, stream)) => Ok((inputs, stream, mcp_lease)),
        Err(error) => {
            mcp_lease.release().await;
            Err(error)
        }
    }
}

/// Collect [`TurnInputs`] and load the [`ConversationStream`] from `ctx`.
///
/// Runs on the message loop before spawning the turn task, so it stays
/// non-blocking with respect to provider calls and MCP server startup.
async fn prepare_turn(
    ctx: &Ctx,
    config: Arc<AppConfig>,
    lock: &ConversationLock,
    chat_request: ChatRequest,
    interrupts: TurnInterrupts,
    mcp_servers: StartupSet,
) -> Result<(TurnInputs, ConversationStream), cmd::Error> {
    // The message has moved from draft to request, so the draft is done. Clearing
    // it here rather than from the caller gives it one owner: a client that
    // cleared its own draft would be racing its debounced save, and losing.
    if let Some(path) = draft_path(ctx.fs_backend.as_deref(), &ctx.workspace, &lock.id(), false)
        && path.exists()
        && let Err(error) = fs::remove_file(&path)
    {
        warn!(%error, "Failed to clear the query draft.");
    }

    // Sending a message counts as using the conversation.
    //
    // Only on this path. At a terminal, activating a conversation is a deliberate
    // act with its own command, and inferring it from a message would overwrite
    // what the user said. A caller reaching in over the protocol has no such act
    // to offer, so the last message is the best evidence of when the conversation
    // was last used, which is what orders the list.
    lock.as_mut()
        .update_metadata(|meta| meta.last_activated_at = chrono::Utc::now());

    // Recorded before the turn, so the conversation carries the change that
    // produced it rather than a turn whose configuration came from nowhere.
    match crate::cmd::query::turn_config_delta(&config, lock) {
        Ok(Some(delta)) => {
            lock.as_mut()
                .update_events(|events| events.add_config_delta(delta));
        }
        Ok(None) => {}
        Err(error) => return Err(cmd::Error::from(error.to_string())),
    }

    let stream = lock.events().clone();

    // Applied after the delta above, so the conversation records what the caller
    // asked for and not these two.
    //
    // A delegated turn has nobody at a keyboard, and both defaults stop to ask:
    // the streaming interrupt opens its menu, and a tool at `ask` waits for
    // approval. Either read blocks on an answer that is not coming, and the turn
    // holds the conversation lock while it waits, so every later request for that
    // conversation is refused as already-locked.
    //
    // Stopping is the only interpretation available without a person. The reply
    // and abort variants need one.
    let mut config = (*config).clone();
    config.interrupt.streaming.action = StreamingInterruptAction::Stop;
    config.interrupt.tool_call.action = ToolInterruptAction::Stop;

    let inputs = TurnInputs::collect(
        ctx,
        Arc::new(config),
        chat_request,
        &stream,
        // Delegated queries declare attachments via configuration and cannot
        // re-attach URLs explicitly.
        &[],
        PendingStreamTrim::default(),
        mcp_servers,
        // A sink, because this turn has no reader at this terminal. Nobody typed
        // it here: it was asked for from somewhere else, and its output belongs to
        // the conversation, which is where whoever asked is reading. Rendering it
        // here would also braid two concurrent turns into one stream with no way
        // to tell them apart.
        Arc::new(Printer::sink()),
        // No terminal to ask at, whatever the host's own terminal looks like. A
        // tool at `ask` runs rather than stopping for approval, matching what
        // `jp query --no-interactive` does.
        false,
        interrupts,
    )
    .await?;

    Ok((inputs, stream))
}

/// Spawn a task to apply a plugin's `compact` request to a conversation.
///
/// Returns `None` once the background task is spawned; the task sends the
/// correlated reply when compaction finishes.
/// Returns `Some` if locking or config resolution fails before the task can
/// start.
fn run_compact(
    ctx: &mut Ctx,
    request: CompactRequest,
    stdin: &Arc<Mutex<ChildStdin>>,
    turns: &mut JoinSet<()>,
) -> Option<HostToPlugin> {
    let CompactRequest {
        id,
        root_key: _,
        conversation,
        compactions,
    } = request;
    let failed = |message: String| Some(action_failed(id.clone(), "compact", message));

    let lock = match lock_existing(ctx, &conversation) {
        Ok(lock) => lock,
        Err(error) => return failed(error),
    };
    let config = match conversation_config(ctx, &lock, &[]) {
        Ok(config) => config,
        Err(error) => return failed(error),
    };

    let stdin = Arc::clone(stdin);
    turns.spawn(async move {
        let reply = match compaction::compact(&compactions, &config, lock).await {
            Ok(compactions) => HostToPlugin::Compacted(CompactedResponse {
                id,
                conversation,
                compactions,
            }),
            Err(error) => {
                warn!(%conversation, %error, "A compaction failed.");
                action_failed(id, "compact", error)
            }
        };

        // A writer that panicked mid-message leaves the lock poisoned. The pipe
        // itself is still usable, and the plugin is waiting on this reply.
        let mut writer = stdin.lock().unwrap_or_else(PoisonError::into_inner);
        drop(write_message(&mut *writer, &reply));
    });

    None
}

/// Decide how a conversation nobody has named gets a title from its first
/// message.
///
/// A leading markdown heading is written straight to the conversation.
/// Anything else needs the model, and comes back as a task for the caller to
/// run.
/// Returns `None` when the conversation already has a title, already has
/// events, or the configuration asks for neither route.
fn resolve_title(
    config: &AppConfig,
    lock: &ConversationLock,
    stream: &ConversationStream,
    chat_request: &ChatRequest,
) -> Option<TitleGeneratorTask> {
    if lock.metadata().title.is_some() || !stream.is_empty() {
        return None;
    }

    match resolve_new_title(
        config.conversation.title.from_heading,
        config.conversation.title.generate.auto,
        &chat_request.content,
    ) {
        NewTitle::FromHeading(title) => {
            debug!(conversation = %lock.id(), "Titling from the prompt's leading heading.");
            lock.as_mut()
                .update_metadata(|meta| meta.title = Some(title));
            None
        }
        NewTitle::Generate => {
            // The title model is configured separately from the assistant's, so
            // a broken one must not take the turn down with it.
            let mut events = stream.clone();
            events.start_turn(chat_request.clone());

            match TitleGeneratorTask::new(
                lock.id(),
                events,
                config,
                false,
                background_notice_sink("title generation"),
            ) {
                Ok(task) => Some(task),
                Err(error) => {
                    warn!(%error, "Skipping title generation.");
                    None
                }
            }
        }
        NewTitle::Skip => None,
    }
}

/// A title request in flight, yielding `None` when it produced nothing usable.
type TitleFuture = Pin<Box<dyn Future<Output = Option<String>> + Send>>;

/// Ask the title model for a name, reporting a failure rather than returning
/// it: a conversation without a generated title is still a working one.
async fn generate_title(task: TitleGeneratorTask, conversation: ConversationId) -> Option<String> {
    match task.generate().await {
        Ok(Some(title)) => {
            // Debug-formatted: logs reach the terminal without passing the
            // printer, and a title is the model's text.
            debug!(%conversation, ?title, "Generated a conversation title.");
            Some(title)
        }
        Ok(None) => {
            warn!(%conversation, "The title model answered without a title.");
            None
        }
        Err(error) => {
            warn!(%error, %conversation, "Failed to generate a title.");
            None
        }
    }
}

/// Run a turn with its title request beside it.
///
/// A title that arrives while the turn is running goes to `write`, which has
/// the turn's lock to write it through.
/// One still outstanding when the turn ends is handed back rather than waited
/// for: the turn's answer is what a client waits on before sending its next
/// message, and that message is refused for as long as this turn holds the
/// conversation.
async fn beside_title<T>(
    turn: impl Future<Output = T>,
    title: Option<TitleFuture>,
    write: impl FnOnce(String),
) -> (T, Option<TitleFuture>) {
    let Some(mut title) = title else {
        return (turn.await, None);
    };

    tokio::pin!(turn);

    tokio::select! {
        // The title first when both are ready, so it is written through the lock
        // already held rather than handed on to take one of its own.
        biased;

        generated = &mut title => {
            if let Some(generated) = generated {
                write(generated);
            }

            (turn.await, None)
        }

        outcome = &mut turn => (outcome, Some(title)),
    }
}

/// Name a conversation, unless it already has a name.
///
/// A title can arrive after the turn it was generated for, by which time the
/// user may have renamed the conversation themselves.
fn write_title(lock: &ConversationLock, title: String) {
    if lock.metadata().title.is_some() {
        debug!(conversation = %lock.id(), "Already titled; dropping the generated title.");
        return;
    }

    let mut conv = lock.as_mut();
    conv.update_metadata(|meta| meta.title = Some(title));
    if let Err(error) = conv.flush() {
        warn!(%error, conversation = %lock.id(), "Failed to persist the generated title.");
    }
}

/// In-flight turn summary task handle.
type SummaryRequest = TaskHandle<Option<TurnSummaries>>;

/// Spawn background turn summarization for completed unsummarized turns in
/// `stream`.
fn start_turn_summaries(
    config: &AppConfig,
    lock: &ConversationLock,
    stream: &ConversationStream,
    persist: bool,
) -> Option<SummaryRequest> {
    let conversation = lock.id();
    let task = resolve_turn_summaries(config, conversation, stream, persist)?;
    Some(tokio::spawn(generate_summaries(task, conversation)))
}

fn resolve_turn_summaries(
    config: &AppConfig,
    conversation: ConversationId,
    stream: &ConversationStream,
    persist: bool,
) -> Option<TurnSummaryTask> {
    if !persist || !config.conversation.turn_summary.generate.auto {
        return None;
    }

    let notices = background_notice_sink("turn summary");
    match TurnSummaryTask::new(conversation, stream, config, notices) {
        Ok(task) => task,
        Err(error) => {
            warn!(%error, %conversation, "Skipping turn summaries.");
            None
        }
    }
}

async fn generate_summaries(
    task: TurnSummaryTask,
    conversation: ConversationId,
) -> Option<TurnSummaries> {
    match task.generate().await {
        Ok(summaries) => Some(summaries),
        Err(error) => {
            warn!(%error, %conversation, "Failed to summarize turns.");
            None
        }
    }
}

/// Persist completed turn summaries through `lock`, or forward an in-flight
/// task to `late` for storage under `root_key`.
async fn settle_summaries(
    summaries: Option<SummaryRequest>,
    lock: &ConversationLock,
    late: &LateWrites,
    root_key: &str,
) {
    let Some(summaries) = summaries else {
        return;
    };

    if !summaries.is_finished() {
        late.follow_summaries(root_key.to_owned(), summaries);
        return;
    }

    match summaries.await {
        Ok(Some(summaries)) => summaries.store(lock),
        Ok(None) => {}
        Err(error) => warn!(%error, conversation = %lock.id(), "Turn summary request failed."),
    }
}

/// Background title or summary result that completed after its turn released
/// the conversation lock.
enum Arrival {
    Title(ArrivedTitle),
    Summaries(TurnSummaries),
}

/// A completed background [`Arrival`] paired with the root key where its turn
/// ran.
struct RootArrival {
    root_key: String,
    arrival: Arrival,
}

struct ArrivedTitle {
    conversation: ConversationId,
    title: String,
}

/// Coordinator for title and summary writes that finish after their turn has
/// released the conversation lock.
///
/// Acquiring a conversation lock requires the target root's `&Workspace`, which
/// is owned by the message loop.
/// A late title that finds the conversation locked is parked in `waiting` and
/// written when that turn calls [`Self::release`].
/// Late turn summaries that find the conversation locked are dropped, since the
/// active turn's own summary request covers the same turns.
#[derive(Clone)]
struct LateWrites {
    waiting: Arc<Mutex<HashMap<ConversationId, String>>>,
    arrived: mpsc::UnboundedSender<RootArrival>,
}

impl LateWrites {
    fn new() -> (Self, mpsc::UnboundedReceiver<RootArrival>) {
        let (arrived, rx) = mpsc::unbounded_channel();
        let late = Self {
            waiting: Arc::default(),
            arrived,
        };

        (late, rx)
    }

    fn follow_title(&self, root_key: String, conversation: ConversationId, title: TitleFuture) {
        let arrived = self.arrived.clone();
        tokio::spawn(async move {
            if let Some(title) = title.await {
                drop(arrived.send(RootArrival {
                    root_key,
                    arrival: Arrival::Title(ArrivedTitle {
                        conversation,
                        title,
                    }),
                }));
            }
        });
    }

    fn follow_summaries(&self, root_key: String, summaries: SummaryRequest) {
        let arrived = self.arrived.clone();
        tokio::spawn(async move {
            if let Ok(Some(summaries)) = summaries.await {
                drop(arrived.send(RootArrival {
                    root_key,
                    arrival: Arrival::Summaries(summaries),
                }));
            }
        });
    }

    /// Persist `arrived` in the workspace root where its turn ran.
    ///
    /// Requires `ctx` to hold the launch root.
    fn store(&self, roots: &mut Roots, ctx: &mut Ctx, arrived: RootArrival) {
        let RootArrival { root_key, arrival } = arrived;

        match roots.enter(ctx, &root_key) {
            Ok(ctx) => self.offer(&ctx.workspace, arrival),
            Err(error) => debug!(
                root_key,
                error, "Dropping late write because target root could not be entered."
            ),
        }
    }

    fn offer(&self, workspace: &Workspace, arrival: Arrival) {
        match arrival {
            Arrival::Title(title) => self.offer_title(workspace, title),
            Arrival::Summaries(summaries) => {
                let conversation = summaries.conversation_id;
                if let Err(error) = summaries.store_in(workspace) {
                    warn!(%error, %conversation, "Could not lock for turn summaries.");
                }
            }
        }
    }

    fn offer_title(&self, workspace: &Workspace, arrived: ArrivedTitle) {
        let ArrivedTitle {
            conversation,
            title,
        } = arrived;

        let mut waiting = self.waiting.lock().expect("titles lock poisoned");

        // Gone from the index means archived or removed while the model worked.
        let Ok(handle) = workspace.acquire_conversation(&conversation) else {
            debug!(%conversation, "Dropping a title for a conversation that is gone.");
            return;
        };

        match workspace.lock_conversation(handle, None) {
            Ok(LockResult::Acquired(lock)) => write_title(&lock, title),
            Ok(LockResult::AlreadyLocked(_)) => {
                debug!(%conversation, "Conversation is busy; holding its title.");
                waiting.insert(conversation, title);
            }
            Err(error) => warn!(%error, %conversation, "Could not lock for the title."),
        }
    }

    /// Write any title waiting for this conversation, then let go of it.
    fn release(&self, lock: ConversationLock) {
        let mut waiting = self.waiting.lock().expect("titles lock poisoned");
        if let Some(title) = waiting.remove(&lock.id()) {
            write_title(&lock, title);
        }

        drop(lock);
    }
}

/// Flatten an error and its sources into one line.
///
/// JP's error types label a category and carry the cause underneath, so the
/// outermost message alone says "LLM error" where the source says what actually
/// went wrong.
/// A reader across a protocol has no way to ask for the rest, so send all of
/// it.
pub(super) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut out = error.to_string();
    let mut source = error.source();

    while let Some(cause) = source {
        let text = cause.to_string();
        // Wrappers often restate their source; saying it twice helps nobody.
        if !out.contains(&text) {
            let _ = write!(out, ": {text}");
        }
        source = cause.source();
    }

    out
}

/// An error response to a `query` request.
fn query_error(id: Option<String>, message: String) -> HostToPlugin {
    HostToPlugin::Error(ErrorResponse {
        id,
        request: Some("query".to_owned()),
        message,
    })
}

/// Whether the message loop carries on after a request.
#[derive(Debug, PartialEq)]
enum Flow {
    Continue,
    Stop,
}

/// The turns this host is running, and how to reach each one.
///
/// An interrupt names the conversation it means, because a host runs several
/// turns at once and stopping the wrong one is worse than stopping nothing.
///
/// An entry lives for exactly as long as its turn: registered before the turn
/// starts, removed once it ends.
/// A request that arrives a moment too late therefore finds nothing, and one
/// that is queued but never read is refused when the turn ends; either way it
/// is told so rather than being dropped, which is what lets a client tell an
/// interrupted turn from one that had already finished.
#[derive(Clone, Default)]
struct RunningTurns(Arc<Mutex<HashMap<ConversationId, TurnInterruptSender>>>);

impl RunningTurns {
    /// Open the interrupt channel for a turn about to start on `conversation`.
    ///
    /// Returns the end the turn keeps.
    /// Any earlier entry for the same conversation is replaced, which cannot
    /// happen while the conversation lock is doing its job.
    fn register(&self, conversation: ConversationId) -> TurnInterrupts {
        let (tx, interrupts) = TurnInterrupts::channel();
        self.0
            .lock()
            .expect("running turns lock poisoned")
            .insert(conversation, tx);

        interrupts
    }

    /// Forget the turn on `conversation`.
    fn finished(&self, conversation: ConversationId) {
        self.0
            .lock()
            .expect("running turns lock poisoned")
            .remove(&conversation);
    }

    /// Send [`InterruptAction::Stop`] to every running turn.
    ///
    /// Skips turns whose interrupt channel is already closed or full.
    fn stop_all(&self) {
        // A panic elsewhere leaves the map as it was, and the turns in it
        // still have to be stopped.
        let turns = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        for (conversation, sender) in turns.iter() {
            match sender.try_send(InterruptAction::Stop) {
                Ok(_) => debug!(%conversation, "Asked a turn to stop for shutdown."),
                Err(error) => debug!(%conversation, %error, "Could not ask a turn to stop."),
            }
        }
    }

    /// Queue `action` for the turn running on `conversation`.
    ///
    /// The [`Delivery`] resolves once the turn acts on it.
    /// The error is the message to report, phrased for whoever sent the
    /// interrupt.
    fn interrupt(
        &self,
        conversation: ConversationId,
        action: InterruptAction,
    ) -> Result<Delivery, String> {
        let sender = self
            .0
            .lock()
            .expect("running turns lock poisoned")
            .get(&conversation)
            .cloned()
            .ok_or_else(|| format!("no turn is running on conversation {conversation}"))?;

        sender.try_send(action).map_err(|error| match error {
            TrySendError::Closed(_) => {
                format!("the turn on conversation {conversation} has ended")
            }
            TrySendError::Full(_) => format!(
                "the turn on conversation {conversation} has not caught up with the interrupts \
                 already sent"
            ),
        })
    }
}

/// Queue an interrupt for the turn it names.
///
/// The interrupt is queued before this returns, whether or not anyone waits for
/// the answer.
/// Returns the answer to send, which is ready once the turn has acted on the
/// interrupt or ended without doing so, or `None` when the request carried no
/// id: a plugin that is not waiting for one has nowhere to put an uncorrelated
/// response.
fn handle_interrupt(
    req: InterruptRequest,
    turns: &RunningTurns,
) -> Option<impl Future<Output = HostToPlugin> + Send + 'static> {
    let queued = parse_conversation_id(&req.conversation)
        .and_then(|id| Ok((id, requested_action(&req)?)))
        .and_then(|(id, action)| turns.interrupt(id, action));

    match &queued {
        Ok(_) => debug!(
            conversation = %req.conversation,
            action = ?req.action,
            "Queued an interrupt on a plugin's behalf."
        ),
        Err(error) => debug!(
            conversation = %req.conversation,
            action = ?req.action,
            error,
            "Could not interrupt a turn on a plugin's behalf."
        ),
    }

    let id = req.id?;
    let conversation = req.conversation;

    Some(async move {
        let delivered = match queued {
            Ok(delivery) => delivery.await.map_err(|_| {
                format!("the turn on conversation {conversation} ended before acting on this")
            }),
            Err(message) => Err(message),
        };

        match delivered {
            Ok(()) => HostToPlugin::Done(DoneResponse { id: Some(id) }),
            Err(message) => HostToPlugin::Error(ErrorResponse {
                id: Some(id),
                request: Some("interrupt".to_owned()),
                message,
            }),
        }
    })
}

/// Read the interrupt a request is asking for.
///
/// The error is the message to report: a `reply` without anything to say is the
/// one combination the wire format allows and a turn cannot act on.
fn requested_action(request: &InterruptRequest) -> Result<InterruptAction, String> {
    match request.action {
        WireAction::Stop => Ok(InterruptAction::Stop),
        WireAction::Abort => Ok(InterruptAction::Abort),
        WireAction::Reply => {
            let content = request
                .content
                .as_deref()
                .map(str::trim)
                .filter(|content| !content.is_empty())
                .ok_or("a reply needs `content`")?;

            Ok(InterruptAction::Reply {
                content: content.to_owned(),

                // Typed somewhere else entirely, so the terminal the turn runs
                // in has never seen it.
                echo: true,
            })
        }
    }
}

/// Answer one request from the plugin.
///
/// Runs with the writer lock held, so everything here has to be quick: anything
/// that blocks on the user is answered by the caller, before the lock is taken.
fn handle_request(
    msg: PluginToHost,
    writer: &mut impl Write,
    workspace: &mut Workspace,
    session: Option<&Session>,
    fs_backend: Option<&FsStorageBackend>,
) -> Result<Flow, cmd::Error> {
    match msg {
        PluginToHost::Ready(ready) => {
            // The plugin states what it needs, so a mismatch is caught here
            // rather than several messages later, when the host hits something it
            // cannot parse and the plugin blocks on the reply.
            if ready.protocol > PROTOCOL_VERSION {
                return Err(cmd::Error::from(format!(
                    "this plugin needs protocol {}, and this `jp` speaks {PROTOCOL_VERSION}. \
                     Reinstall the two together.",
                    ready.protocol,
                )));
            }
            debug!(protocol = ready.protocol, "Plugin signaled ready.");
        }

        PluginToHost::ListConversations(req) => {
            refresh_conversations(workspace);
            let response = handle_list_conversations(workspace, req.id);
            write_message(writer, &response)?;
        }

        PluginToHost::ReadEvents(req) => {
            refresh_conversations(workspace);
            let response = handle_read_events(workspace, &req.conversation, req.id);
            write_message(writer, &response)?;
        }

        PluginToHost::ArchiveConversation(req) => {
            let response = handle_archive(workspace, session, &req.conversation, req.id);
            write_message(writer, &response)?;
        }

        PluginToHost::SetTitle(req) => {
            let response = handle_set_title(workspace, session, req);
            write_message(writer, &response)?;
        }

        PluginToHost::ReadDraft(req) => {
            let response = handle_read_draft(fs_backend, workspace, &req.conversation, req.id);
            write_message(writer, &response)?;
        }

        PluginToHost::WriteDraft(req) => {
            let response = handle_write_draft(fs_backend, workspace, req);
            write_message(writer, &response)?;
        }

        PluginToHost::Log(log) => {
            emit_log(&log);
        }

        PluginToHost::Describe(_) => {
            debug!("Ignoring describe in message loop.");
        }

        // Only meaningful when `init` carried a tool call, which a command run
        // never does.
        PluginToHost::ToolOutcome(_) => {
            debug!("Ignoring a tool outcome from a plugin running a command.");
        }

        // Answered by the caller, before the lock this runs under is taken.
        PluginToHost::ListRoots(_)
        | PluginToHost::ReadConfig(_)
        | PluginToHost::ListConfigs(_)
        | PluginToHost::Compose(_)
        | PluginToHost::EditFiles(_)
        | PluginToHost::Query(_)
        | PluginToHost::Compact(_)
        | PluginToHost::Interrupt(_)
        | PluginToHost::Print(_) => {
            unreachable!("answered before the lock")
        }

        PluginToHost::Exit(exit) => {
            debug!(code = exit.code, expected = exit.expected, "Plugin exited.");
            if exit.code == 0 {
                return Ok(Flow::Stop);
            }

            let error = match exit.reason {
                Some(reason) => cmd::Error::from((exit.code, reason)),
                None => cmd::Error::from(exit.code),
            };
            return Err(if exit.expected {
                error.expected()
            } else {
                error
            });
        }
    }

    Ok(Flow::Continue)
}

/// An error against a request that has no response payload of its own.
fn action_failed(id: Option<String>, request: &str, message: String) -> HostToPlugin {
    HostToPlugin::Error(ErrorResponse {
        id,
        request: Some(request.to_owned()),
        message,
    })
}

/// Take the lock a mutation needs, or say why it could not be had.
///
/// A conversation missing from the conversation index is looked up again after
/// the index is re-read from the store.
fn lock_for_action(
    workspace: &mut Workspace,
    session: Option<&Session>,
    conversation: &str,
) -> Result<ConversationLock, String> {
    let id = parse_conversation_id(conversation)?;

    let handle = find_conversation(workspace, &id)
        .map_err(|error| format!("conversation {conversation}: {error}"))?;

    match workspace.lock_conversation(handle, session) {
        Ok(LockResult::Acquired(lock)) => Ok(lock),
        Ok(LockResult::AlreadyLocked(_)) => {
            Err("another process is working on this conversation".to_owned())
        }
        Err(error) => Err(format!("failed to lock the conversation: {error}")),
    }
}

/// Move a conversation to the archive.
///
/// Held under a lock like any other mutation: archiving moves the conversation
/// on disk, and doing that under a running turn would pull the files out from
/// beneath it.
fn handle_archive(
    workspace: &mut Workspace,
    session: Option<&Session>,
    conversation: &str,
    req_id: Option<String>,
) -> HostToPlugin {
    let lock = match lock_for_action(workspace, session, conversation) {
        Ok(lock) => lock,
        Err(message) => return action_failed(req_id, "archive_conversation", message),
    };

    if let Err(error) = workspace.archive_conversation(lock.into_mut()) {
        return action_failed(
            req_id,
            "archive_conversation",
            format!("failed to archive the conversation: {error}"),
        );
    }

    HostToPlugin::Done(DoneResponse { id: req_id })
}

/// Rename a conversation.
///
/// An empty title clears it, which leaves the conversation eligible for a
/// generated one again rather than naming it the empty string.
fn handle_set_title(
    workspace: &mut Workspace,
    session: Option<&Session>,
    req: SetTitleRequest,
) -> HostToPlugin {
    let lock = match lock_for_action(workspace, session, &req.conversation) {
        Ok(lock) => lock,
        Err(message) => return action_failed(req.id, "set_title", message),
    };

    let title = req
        .title
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty());

    let mut conv = lock.into_mut();
    conv.update_metadata(|meta| meta.title = title);

    // Flushed here rather than left to the drop, which reports a failed write to
    // stderr and has no way to hand it back. `done` has to mean the title
    // reached the store.
    if let Err(error) = conv.flush() {
        return action_failed(
            req.id,
            "set_title",
            format!("failed to save the title: {error}"),
        );
    }

    HostToPlugin::Done(DoneResponse { id: req.id })
}

/// Read a conversation named by a plugin.
///
/// The canonical spelling is the one JP prints and a user can paste back into
/// it, `jp-c17000000000`.
/// Bare deciseconds are accepted as well, since that is what the wire carried
/// before the two agreed.
fn parse_conversation_id(conversation: &str) -> Result<ConversationId, String> {
    conversation
        .parse()
        .or_else(|_| ConversationId::try_from_deciseconds_str(conversation))
        .map_err(|error| format!("invalid conversation ID `{conversation}`: {error}"))
}

/// Where a conversation's query draft lives, if user-local storage is
/// configured.
///
/// The same file `jp query` seeds an editor from and writes on interrupt.
/// It is deliberately user-local and never projected into the workspace tree,
/// so a half-written message is not something a teammate can end up with.
///
/// With `create`, a path is derived for a conversation that has no directory
/// yet; without it, an absent directory means an absent draft.
fn draft_path(
    fs_backend: Option<&FsStorageBackend>,
    workspace: &Workspace,
    id: &ConversationId,
    create: bool,
) -> Option<Utf8PathBuf> {
    let fs = fs_backend?;

    // A backend with no user store resolves the conversations directory to the
    // workspace tree, which is the one place a draft may not be written.
    fs.user_storage_path()?;

    if let Some(dir) = fs.find_user_local_conversation_dir(id) {
        return Some(dir.join(crate::editor::QUERY_FILENAME));
    }

    if !create {
        return None;
    }

    // No directory yet, so derive the one `jp query` would use, which puts the
    // conversation's title in the name.
    let title = workspace.acquire_conversation(id).ok().and_then(|handle| {
        workspace
            .metadata(&handle)
            .ok()
            .and_then(|meta| meta.title.clone())
    });

    Some(
        fs.build_conversation_dir(id, title.as_deref(), true)
            .join(crate::editor::QUERY_FILENAME),
    )
}

/// Read the stored draft, or `None` when there is none.
///
/// Only an absent file counts as an absent draft.
/// Anything else — unreadable permissions, a failed read, bytes that are not
/// UTF-8 — is an error, so a draft the host cannot see is never reported as
/// one that isn't there.
fn read_draft_file(path: &Utf8Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("failed to read the draft: {error}")),
    }
}

/// Read a conversation's query draft.
///
/// An absent draft is not an error: most conversations do not have one, and the
/// answer is an empty draft with no revision.
/// The revision covers the stored file, of which the answer's content is the
/// query section.
fn handle_read_draft(
    fs_backend: Option<&FsStorageBackend>,
    workspace: &Workspace,
    conversation: &str,
    req_id: Option<String>,
) -> HostToPlugin {
    let failed = |message: String| {
        HostToPlugin::Error(ErrorResponse {
            id: req_id.clone(),
            request: Some("read_draft".to_owned()),
            message,
        })
    };

    let id = match parse_conversation_id(conversation) {
        Ok(id) => id,
        Err(message) => return failed(message),
    };

    let stored = match draft_path(fs_backend, workspace, &id, false) {
        Some(path) => match read_draft_file(&path) {
            Ok(stored) => stored,
            Err(message) => return failed(message),
        },
        None => None,
    };

    HostToPlugin::Draft(DraftResponse {
        id: req_id,
        conversation: conversation.to_owned(),
        revision: stored.as_deref().map(draft_revision),
        content: stored
            .as_deref()
            .map_or_default(draft_query_text)
            .to_owned(),
        conflict: false,
    })
}

/// Replace a conversation's query draft.
///
/// The `revision` names the version the caller edited.
/// A draft that has moved on since is reported back rather than overwritten:
/// the other writer's text is exactly what the caller has not seen.
///
/// A conversation that does not exist is an error, rather than a draft written
/// somewhere nothing will read it.
fn handle_write_draft(
    fs_backend: Option<&FsStorageBackend>,
    workspace: &Workspace,
    req: WriteDraftRequest,
) -> HostToPlugin {
    let failed = |message: String| {
        HostToPlugin::Error(ErrorResponse {
            id: req.id.clone(),
            request: Some("write_draft".to_owned()),
            message,
        })
    };

    let id = match parse_conversation_id(&req.conversation) {
        Ok(id) => id,
        Err(message) => return failed(message),
    };

    let Some(path) = draft_path(fs_backend, workspace, &id, true) else {
        return failed("this workspace has no user-local storage for drafts".to_owned());
    };

    // A conversation that is gone — archived, or removed — gets no draft
    // directory of its own: `jp query` never looks there, and unarchiving one
    // deletes whatever occupies the live path.
    //
    // Asked of the store rather than of the conversation index: the index is a
    // snapshot taken when the host started, and a host that stays up for hours
    // holds it while another process archives.
    if fs_backend.is_none_or(|fs| fs.find_conversation_dir(&id).is_none()) {
        return failed(format!(
            "conversation `{}` does not exist",
            req.conversation
        ));
    }

    let current = match read_draft_file(&path) {
        Ok(current) => current,
        Err(message) => return failed(message),
    };
    let current_revision = current.as_deref().map(draft_revision);

    if current_revision != req.revision {
        return HostToPlugin::Draft(DraftResponse {
            id: req.id,
            conversation: req.conversation,
            content: current
                .as_deref()
                .map_or_default(draft_query_text)
                .to_owned(),
            revision: current_revision,
            conflict: true,
        });
    }

    // An empty draft is no draft: a blank file left behind would have the CLI
    // seed an editor with nothing and treat it as a recovery copy.
    if req.content.is_empty() {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return failed(format!("failed to remove the draft: {error}")),
        }

        return HostToPlugin::Draft(DraftResponse {
            id: req.id,
            conversation: req.conversation,
            content: String::new(),
            revision: None,
            conflict: false,
        });
    }

    if let Some(parent) = path.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return failed(format!("failed to create the draft directory: {error}"));
    }

    if let Err(error) = write_draft_file(&path, &req.content) {
        return failed(format!("failed to write the draft: {error}"));
    }

    HostToPlugin::Draft(DraftResponse {
        id: req.id,
        conversation: req.conversation,
        revision: Some(draft_revision(&req.content)),
        content: req.content,
        conflict: false,
    })
}

/// Every configuration a query can name, from the same roots `--cfg` searches.
///
/// Roots are searched independently, and a segment present in more than one is
/// still one selectable thing, because naming it merges all of them.
/// Sorted and deduplicated for that reason.
fn handle_list_configs(
    config: &AppConfig,
    workspace: &Workspace,
    fs_backend: Option<&FsStorageBackend>,
    req_id: Option<String>,
) -> HostToPlugin {
    let roots = config_search_roots(Some(workspace), fs_backend);

    let mut segments = BTreeSet::new();
    for root in &roots {
        for load_path in &config.config_load_paths {
            let Ok(dir) = Utf8PathBuf::try_from(load_path.to_path(root)) else {
                continue;
            };

            segments.extend(list_configs_in_load_path(&dir));
        }
    }

    let data = segments
        .into_iter()
        .map(|segment| {
            let (namespace, name) = match segment.rsplit_once('/') {
                Some((namespace, name)) => (namespace.to_owned(), name.to_owned()),
                None => (String::new(), segment.clone()),
            };

            ConfigEntry {
                segment,
                namespace,
                name,
            }
        })
        .collect();

    HostToPlugin::Configs(ConfigsResponse { id: req_id, data })
}

/// Re-read the conversation index, dropping what this process has cached.
///
/// A plugin host is long-lived and does not own the store: a `jp query` in
/// another terminal, or another plugin, appends events to a conversation whose
/// metadata and stream this process loaded once and would otherwise keep
/// serving forever.
/// Re-reading the index clears both caches, so the read that follows comes from
/// disk, and conversations created or deleted since startup appear and
/// disappear.
///
/// The scan is a directory listing per storage root; metadata and streams stay
/// lazy, so only what the request actually reads is loaded again.
///
/// Deliberately not a sanitize pass: that repairs a store on startup and can
/// move broken conversations aside, which is not a thing a page view should do.
fn refresh_conversations(workspace: &mut Workspace) {
    trace!("Re-reading the conversation index for a plugin request.");
    workspace.load_conversation_index();
}

/// Acquire a handle to conversation `id`, re-reading the conversation index
/// when `id` is not in it.
///
/// The index is a snapshot of the store, so it lacks a conversation that
/// another process created after the snapshot was taken.
/// The index is only re-read on a miss, and a conversation the store does not
/// hold either is reported as not found.
fn find_conversation(
    workspace: &mut Workspace,
    id: &ConversationId,
) -> Result<ConversationHandle, jp_workspace::Error> {
    if let Ok(handle) = workspace.acquire_conversation(id) {
        return Ok(handle);
    }

    refresh_conversations(workspace);
    workspace.acquire_conversation(id)
}

fn handle_list_conversations(workspace: &Workspace, req_id: Option<String>) -> HostToPlugin {
    let data: Vec<ConversationSummary> = workspace
        .conversations()
        .map(|(id, meta)| ConversationSummary {
            id: id.to_string(),
            title: meta.title.clone(),
            last_activated_at: meta.last_activated_at,
            pinned_at: meta.pinned_at,
            events_count: meta.events_count,
        })
        .collect();

    HostToPlugin::Conversations(ConversationsResponse { id: req_id, data })
}

fn handle_read_events(
    workspace: &Workspace,
    conversation_id: &str,
    req_id: Option<String>,
) -> HostToPlugin {
    let conv_id = match parse_conversation_id(conversation_id) {
        Ok(id) => id,
        Err(message) => {
            return HostToPlugin::Error(ErrorResponse {
                id: req_id,
                request: Some("read_events".to_owned()),
                message,
            });
        }
    };

    let handle = match workspace.acquire_conversation(&conv_id) {
        Ok(h) => h,
        Err(e) => {
            return HostToPlugin::Error(ErrorResponse {
                id: req_id,
                request: Some("read_events".to_owned()),
                message: format!("conversation not found: {e}"),
            });
        }
    };

    let events = match workspace.events(&handle) {
        Ok(stream) => stream,
        Err(e) => {
            return HostToPlugin::Error(ErrorResponse {
                id: req_id,
                request: Some("read_events".to_owned()),
                message: format!("failed to load events: {e}"),
            });
        }
    };

    // Serialize events to JSON values, then decode base64-encoded storage
    // fields so plugins receive plain text.
    let (_, mut event_values) = match events.to_parts() {
        Ok(parts) => parts,
        Err(e) => {
            return HostToPlugin::Error(ErrorResponse {
                id: req_id,
                request: Some("read_events".to_owned()),
                message: format!("failed to serialize events: {e}"),
            });
        }
    };

    for value in &mut event_values {
        jp_conversation::decode_event_value(value);
    }

    // Carried here so labelling one conversation doesn't cost a plugin the whole
    // conversation list, which reads every conversation's metadata.
    let title = workspace
        .metadata(&handle)
        .ok()
        .and_then(|meta| meta.title.clone());

    HostToPlugin::Events(EventsResponse {
        id: req_id,
        conversation: conversation_id.to_owned(),
        lock: lock_state(workspace, &conv_id),
        title,
        data: event_values,
    })
}

/// Whether a turn is running on a conversation, and whose it is.
///
/// Read from the lock rather than from the transcript: a stream ending in a
/// request looks identical whether a turn is running, was interrupted, or
/// failed outright.
///
/// A lock file outlives the process that wrote it when that process is killed,
/// so a recorded holder that is no longer alive counts as no holder at all.
/// Otherwise a crashed run would leave a conversation looking busy forever.
fn lock_state(workspace: &Workspace, id: &ConversationId) -> LockState {
    workspace
        .conversation_lock_info(id)
        .filter(|info| is_process_alive(info.pid))
        .map_or(LockState::Free, |info| {
            if info.pid == std::process::id() {
                LockState::Here
            } else {
                LockState::Elsewhere
            }
        })
}

fn handle_read_config(
    config_json: &Value,
    path: Option<String>,
    req_id: Option<String>,
) -> HostToPlugin {
    let data = match &path {
        Some(path) => {
            let mut current = config_json;
            for segment in path.split('.') {
                match current.get(segment) {
                    Some(v) => current = v,
                    None => {
                        return HostToPlugin::Error(ErrorResponse {
                            id: req_id,
                            request: Some("read_config".to_owned()),
                            message: format!("config path not found: {path}"),
                        });
                    }
                }
            }
            current.clone()
        }
        None => config_json.clone(),
    };

    HostToPlugin::Config(ConfigResponse {
        id: req_id,
        path,
        data,
    })
}

/// Serialize a plugin log's structured fields as compact JSON, or return `None`
/// if empty.
fn log_fields(log: &LogMessage) -> Option<String> {
    (!log.fields.is_empty()).then(|| Value::Object(log.fields.clone()).to_string())
}

fn emit_log(log: &LogMessage) {
    // `tracing` requires static field names at compile time, so dynamic plugin
    // fields are serialized into a single `fields` attribute.
    let fields = log_fields(log);
    let fields = fields.as_deref().map(tracing::field::display);

    match log.level.as_str() {
        "trace" => trace!(target: "plugin", fields, message = %log.message),
        "debug" => debug!(target: "plugin", fields, message = %log.message),
        "info" => tracing::info!(target: "plugin", fields, message = %log.message),
        "warn" => warn!(target: "plugin", fields, message = %log.message),
        "error" => error!(target: "plugin", fields, message = %log.message),
        _ => {
            warn!(target: "plugin", level = %log.level, fields, message = %log.message, "unknown log level");
        }
    }
}

fn write_message(writer: &mut impl Write, msg: &HostToPlugin) -> Result<(), cmd::Error> {
    let json = serde_json::to_string(msg)
        .map_err(|e| cmd::Error::from(format!("failed to serialize message: {e}")))?;
    writeln!(writer, "{json}")
        .map_err(|e| cmd::Error::from(format!("failed to write to plugin stdin: {e}")))?;
    writer
        .flush()
        .map_err(|e| cmd::Error::from(format!("failed to flush plugin stdin: {e}")))?;
    Ok(())
}

/// Check if a process is still alive by PID.
#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
    // kill with signal 0 checks existence without sending a signal.
    unsafe { libc::kill(libc::pid_t::from(pid.cast_signed()), 0) == 0 }
}

/// Check if a process is still alive by PID.
#[cfg(windows)]
fn is_process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok != 0 && (exit_code as i32) == STILL_ACTIVE
    }
}

/// Refuse a plugin its configuration denies.
///
/// Checked before anything else, including downloading an official plugin:
/// there is no point fetching a binary this run will not start.
fn check_not_denied(name: &str, plugins_config: &PluginsConfig) -> Result<(), cmd::Error> {
    let command = &plugins_config.command;
    let own = command.get(name).and_then(|c| c.run);

    if let Some(refusal) = denial(name, own, Some(command.defaults.run)) {
        return Err(cmd::Error::from(refusal));
    }

    Ok(())
}

/// Ask an admitted plugin to describe itself, and check the answer against the
/// binary's manifest.
///
/// The manifest and the answer come from one binary, so a difference is an
/// error, not a choice between the two.
/// For a binary without a manifest there is nothing to compare, and the caller
/// decides what the answer is worth.
///
/// Cancelling `cancel` stops the plugin and everything it started, and the call
/// fails as interrupted.
///
/// # Errors
///
/// Fails when the plugin gives no answer, an answer whose manifest fields are
/// unusable, or one that disagrees with its manifest, and when `cancel` is
/// cancelled before it answers.
pub(crate) fn describe(
    plugin: &LocalPlugin,
    cancel: &CancellationToken,
) -> Result<DescribeResponse, cmd::Error> {
    let name = &plugin.name;
    let path = &plugin.path;

    let answer = describe_plugin(path, cancel);
    if cancel.is_cancelled() {
        return Err(cmd::Error::interrupted());
    }

    let answer =
        answer.ok_or_else(|| format!("the plugin `{name}` at {path} did not describe itself"))?;

    answer
        .manifest
        .check()
        .map_err(|e| format!("the plugin `{name}` at {path} describes itself unusably: {e}"))?;

    if let Some(manifest) = plugin.manifest.valid() {
        let differs = manifest_differences(manifest, &answer.manifest);
        if !differs.is_empty() {
            return Err(format!(
                "the plugin `{name}` at {path} describes itself differently from its manifest \
                 ({}), so it does not run",
                differs.join(", ")
            )
            .into());
        }
    }

    Ok(answer)
}

/// The fields in which two manifests differ, by name.
fn manifest_differences(a: &Manifest, b: &Manifest) -> Vec<&'static str> {
    let mut differs = Vec::new();
    if a.protocol != b.protocol {
        differs.push("protocol");
    }
    if a.description != b.description {
        differs.push("description");
    }
    if a.command != b.command {
        differs.push("command");
    }
    differs
}

/// Send a `Describe` request to a plugin and return its metadata.
///
/// Spawns the binary, sends `{"type":"describe"}`, reads one response line, and
/// returns the parsed [`DescribeResponse`].
/// Returns `None` if the plugin doesn't support describe or fails to respond.
///
/// The plugin and everything it started are killed once the answer is read, or
/// once reading it failed: the plugin has nothing left to do, and one that
/// keeps running would otherwise be waited on forever.
/// They are killed as well when `cancel` is cancelled before the answer comes,
/// which ends the read, and `None` is returned.
fn describe_plugin(binary: &Utf8Path, cancel: &CancellationToken) -> Option<DescribeResponse> {
    if cancel.is_cancelled() {
        return None;
    }

    let mut command = Command::new(binary);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // Its own group, as for a run, so the group is what `ProcessTree` kills.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }

    // Suspended until it is in its job, as for a run, so nothing it starts
    // escapes the job.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        use windows_sys::Win32::System::Threading::CREATE_SUSPENDED;
        command.creation_flags(CREATE_SUSPENDED);
    }

    let mut child = command.spawn().ok()?;
    let tree = Arc::new(ProcessTree::new(&child));

    #[cfg(windows)]
    {
        use super::process_tree::resume_suspended;

        if resume_suspended(child.id()).is_err() {
            tree.terminate();
            tree.finish(&mut child);
            return None;
        }
    }

    // The read below blocks, so a cancellation is acted on from a thread of
    // its own: killing the tree closes the plugin's stdout, which ends the
    // read.
    let done = CancellationToken::new();
    let watcher = {
        let (tree, cancel, done) = (Arc::clone(&tree), cancel.clone(), done.clone());
        thread::spawn(move || {
            let cancelled = futures::executor::block_on(async {
                tokio::select! {
                    () = cancel.cancelled() => true,
                    () = done.cancelled() => false,
                }
            });

            if cancelled {
                tree.terminate();
            }
        })
    };

    let answer = read_describe(&mut child);

    // Joined before the child is reaped, so nothing signals the group once its
    // id can be reused.
    done.cancel();
    drop(watcher.join());

    tree.terminate();
    tree.finish(&mut child);

    answer
}

/// Ask a spawned plugin to describe itself, and read its one-line answer.
fn read_describe(child: &mut Child) -> Option<DescribeResponse> {
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let json = serde_json::to_string(&HostToPlugin::Describe).ok()?;
    writeln!(stdin, "{json}").ok()?;
    stdin.flush().ok()?;

    // Closed, so a plugin reading for more messages sees the end of them.
    drop(stdin);

    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).ok()?;

    match serde_json::from_str(line.trim()).ok()? {
        PluginToHost::Describe(answer) => Some(answer),
        _ => None,
    }
}

/// The registry to route with.
///
/// The cached copy, refreshed first only when nothing installed claims the
/// command and the cache is missing or stale: an official command published
/// since the cache was written would otherwise be reported as unknown.
/// Running a command a plugin on this machine claims never reaches the network.
async fn registry_for(args: &[String], local: &[LocalPlugin]) -> Option<Registry> {
    let cached = registry::load_cached();
    let route = routing::route(args, local, cached.as_ref());

    if needs_registry(args, &route)
        && let Some(fresh) = registry::refresh(Refresh::WhenStale).await
    {
        return Some(fresh);
    }

    cached
}

/// Whether routing `args` against the cached registry leaves the command to
/// something only the registry can supply.
///
/// A command group answers for itself and its help, but a command under it that
/// the cache does not list may have been published since the cache was written.
fn needs_registry(args: &[String], route: &Result<Route<'_>, RouteError>) -> bool {
    match route {
        Ok(Route::NotFound | Route::ThirdParty { .. } | Route::Official { binary: None, .. }) => {
            true
        }
        Ok(Route::Group { consumed, .. }) => {
            let rest = &args[*consumed..];
            !rest.is_empty() && !is_help(rest)
        }
        _ => false,
    }
}

/// The plugin binaries on this machine, with the manifests their approvals
/// recorded filled in for those whose file carries none.
pub(crate) fn local_plugins(approvals: &ApprovalStore) -> Vec<LocalPlugin> {
    let mut local = discovery::discover();
    approvals.apply_recorded(&mut local);
    local
}

/// Install the official plugin the arguments route to, when it is not installed
/// yet.
///
/// Returns the plugin binaries on this machine afterwards, for routing again:
/// the rules that decide between claims apply to a new binary like to any
/// other.
/// An installed official plugin is left as it is; `jp plugin update` updates
/// it.
async fn install_missing_official(
    args: &[String],
    local: Vec<LocalPlugin>,
    registry: Option<&Registry>,
    plugins_config: &PluginsConfig,
    approvals: &mut ApprovalStore,
    printer: &Printer,
) -> Result<Vec<LocalPlugin>, cmd::Error> {
    let (
        Some(reg),
        Ok(Route::Official {
            key,
            entry,
            binary: None,
            ..
        }),
    ) = (registry, routing::route(args, &local, registry))
    else {
        return Ok(local);
    };

    let id = &entry.id;
    check_not_denied(id, plugins_config)?;

    if registry::downloads_disabled() {
        return Err(format!(
            "`jp {key}` is provided by the official plugin `{id}`, which is not installed, and \
             JP_NO_PLUGIN_DOWNLOAD is set. Install it with `jp plugin install {id}`."
        )
        .into());
    }

    install::install_official(reg, key, approvals, printer).await?;
    Ok(local_plugins(approvals))
}

/// Whether the arguments after the command ask for nothing but its help.
fn is_help(rest: &[String]) -> bool {
    !rest.is_empty() && rest.iter().all(|a| a == "-h" || a == "--help")
}

/// Show a plugin's help, from a fresh `describe`, and the commands other
/// plugins add under it.
///
/// `cancel` stops the plugin if it is cancelled before the plugin answers.
fn show_help(
    plugin: &LocalPlugin,
    path: &[String],
    local: &[LocalPlugin],
    registry: Option<&Registry>,
    cancel: &CancellationToken,
) -> cmd::Output {
    let describe = describe(plugin, cancel)?;

    let mut out = std::io::stdout().lock();
    drop(writeln!(out, "{}", describe.help.trim_end()));

    let children = help::children(path, local, registry);
    if !children.is_empty() {
        drop(write!(
            out,
            "\n{}",
            help::render_listing("Plugins:", &children)
        ));
    }

    Ok(())
}

/// Answer a command group, which has no binary of its own.
///
/// `jp <group> -h` shows its help; a bare `jp <group>` shows it too and exits
/// with code 2, as a built-in group does; anything else names a command no
/// installed plugin provides, and the third-party plugin that does when the
/// registry lists one.
///
/// `consumed` is how many of `args` name the group.
fn run_group(
    args: &[String],
    consumed: usize,
    entry: &RegistryPlugin,
    local: &[LocalPlugin],
    registry: Option<&Registry>,
) -> cmd::Output {
    let (path, rest) = args.split_at(consumed);
    let text = help::render_group(
        path,
        &entry.description,
        &help::children(path, local, registry),
    );

    if is_help(rest) {
        drop(write!(std::io::stdout().lock(), "{text}"));
        return Ok(());
    }

    if rest.is_empty() {
        drop(write!(std::io::stderr().lock(), "{text}"));
        return Err(cmd::Error::from(2u8));
    }

    let mut message = format!("unrecognized subcommand '{}'\n", rest[0]);
    match third_party_below(args, consumed, registry) {
        Some((key, entry)) => message.push_str(&third_party_hint(key, entry)),
        None => {
            let _ = write!(
                message,
                "\n  No plugin provides `jp {} {}`. Run `jp {} -h` to see what does.",
                path.join(" "),
                rest[0],
                path.join(" "),
            );
        }
    }

    Err(usage_error(message))
}

/// The third-party registry entry that names a command below the group `args`
/// routed to, when there is one.
///
/// `consumed` is how many of `args` name the group.
/// An entry for the group's own path, or for a shorter one, is not what the
/// user typed, so it is not returned.
fn third_party_below<'a>(
    args: &[String],
    consumed: usize,
    registry: Option<&'a Registry>,
) -> Option<(&'a str, &'a RegistryPlugin)> {
    match routing::third_party_hint(args, registry) {
        Route::ThirdParty { key, entry } if routing::segments(key).len() > consumed => {
            Some((key, entry))
        }
        _ => None,
    }
}

/// The lines saying which third-party plugin provides `jp {key}`, and how to
/// install it.
fn third_party_hint(key: &str, entry: &RegistryPlugin) -> String {
    let from = entry
        .repository
        .as_deref()
        .map_or_default(|repository| format!(" ({repository})"));

    format!(
        "\n  `jp {key}` is provided by the third-party plugin `{}`{from}.\n  Install it with `jp \
         plugin install {}`.",
        entry.id, entry.id,
    )
}

/// The error for a command nothing handles.
///
/// Names the third-party plugin that provides it when the registry lists one,
/// and a binary that carries the command's name but no usable manifest.
fn unknown_subcommand_error(
    args: &[String],
    local: &[LocalPlugin],
    third_party: Option<(&str, &RegistryPlugin)>,
) -> cmd::Error {
    let name = args.first().map_or("", String::as_str);
    let mut message = format!("unrecognized subcommand '{name}'\n");

    if let Some((key, entry)) = third_party {
        message.push_str(&third_party_hint(key, entry));
        return usage_error(message);
    }

    let unusable: Vec<_> = local
        .iter()
        .filter(|plugin| plugin.name == name)
        .filter_map(|plugin| Some((plugin, plugin.manifest.problem()?)))
        .collect();

    if unusable.is_empty() {
        message.push_str("\n  No built-in command or plugin handles it.");
    }

    for (plugin, problem) in unusable {
        let _ = write!(
            message,
            "\n  `jp-{name}` at {} has {problem}, so it handles no command.",
            plugin.path,
        );
    }

    usage_error(message)
}

/// Print a clap-formatted usage error, and exit with clap's code for one.
///
/// Uses `Command::error()` for clap's standard error chrome (colored `error:`
/// prefix, usage line, help hint), so an unknown plugin command reads like an
/// unknown built-in one.
fn usage_error(message: String) -> cmd::Error {
    let err = crate::Cli::command().error(clap::error::ErrorKind::InvalidSubcommand, message);
    drop(err.print());
    cmd::Error::from(2u8)
}

/// Dispatch an external plugin subcommand.
///
/// Routes the arguments to a plugin by the commands the plugins on this machine
/// and the official registry entries claim, installs an official plugin typed
/// for the first time, admits the binary, and runs the protocol loop.
/// Called from `Commands::run()` after the normal startup flow.
pub(crate) async fn run_external(args: &[String], ctx: &mut Ctx) -> cmd::Output {
    let config = ctx.config();
    let interactive = ctx.term.interactive;
    let mut approvals = ApprovalStore::load();

    let local = local_plugins(&approvals);
    let registry = registry_for(args, &local).await;
    let local = install_missing_official(
        args,
        local,
        registry.as_ref(),
        &config.plugins,
        &mut approvals,
        &ctx.printer,
    )
    .await?;

    let route = routing::route(args, &local, registry.as_ref())
        .map_err(|error| cmd::Error::from(error.to_string()))?;

    let (plugin, consumed, official) = match route {
        Route::NotFound => return Err(unknown_subcommand_error(args, &local, None)),
        Route::ThirdParty { key, entry } => {
            return Err(unknown_subcommand_error(args, &local, Some((key, entry))));
        }
        Route::Group {
            entry, consumed, ..
        } => {
            return run_group(args, consumed, entry, &local, registry.as_ref());
        }
        Route::Local {
            plugin,
            consumed,
            replaces,
        } => (plugin, consumed, Official {
            official: false,
            sha256: None,
            replaces,
        }),
        Route::Official {
            entry,
            binary: Some(plugin),
            consumed,
            ..
        } => (plugin, consumed, Official {
            official: true,
            sha256: registry::release(entry).map(|release| release.sha256.as_str()),
            replaces: None,
        }),
        Route::Official {
            entry,
            binary: None,
            ..
        } => {
            return Err(format!(
                "`jp-{}` was installed, but no binary for it was found afterwards",
                entry.id
            )
            .into());
        }
    };

    admit(
        plugin,
        official,
        &config.plugins,
        &mut approvals,
        interactive,
        &ctx.printer,
    )?;

    let rest = &args[consumed..];
    if is_help(rest) {
        // A Ctrl-C with no handler pushed cancels the shutdown token, which
        // stops the plugin rather than leaving it running once `jp` exits.
        let cancel = ctx.signals.shutdown_token();
        return show_help(
            plugin,
            &args[..consumed],
            &local,
            registry.as_ref(),
            &cancel,
        );
    }

    let (name, binary) = (plugin.name.clone(), plugin.path.clone());
    debug!(%binary, name, "Dispatching to plugin.");
    run_plugin(&name, &binary, rest, ctx).await
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
