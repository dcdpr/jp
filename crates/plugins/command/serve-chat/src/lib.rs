//! `jp-serve-chat`: a command plugin (`jp serve chat`) that relays messages
//! between a chat app and JP turns.
//!
//! The plugin does not call models or execute tools itself; the `jp` host runs
//! each turn under the configured persona and configuration, just like `jp
//! query`.
//!
//! - `transport` defines the chat transport interface; `signal` implements it
//!   over `signal-cli` in JSON-RPC mode, using `signal_filter` to drop messages
//!   from unserved chats.
//! - `bridge` routes messages from allowed senders to conversations and
//!   schedules turns, with `intake` (backed by `inbox`, `decide`, and `inject`)
//!   classifying incoming messages and running pre-turn context lookups, and
//!   `queue` batching messages awaiting a turn; `turn` builds each turn's
//!   request and runs it on the host.
//! - `checkout` locks the git checkout during turns, pulls when clean, and
//!   pauses the bridge if a turn modifies files outside the writable
//!   directories.
//! - `host` implements the `jp` plugin protocol over stdin and stdout.
//! - `options` parses `plugins.command.serve-chat.options`.

mod answer;
mod bridge;
mod checkout;
mod decide;
mod host;
mod inbox;
mod inject;
mod intake;
mod options;
mod queue;
mod signal;
mod state;
mod text;
mod transport;
mod turn;

use std::{
    env,
    io::{BufRead, Write},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use camino::Utf8PathBuf;
use jp_clock::SystemClock;
use jp_plugin::{
    log::{Level, Log as _, fields},
    message::{HostToPlugin, InitMessage, PluginToHost},
    stdio,
};
use tokio::sync::{mpsc, watch};

use crate::{
    bridge::Bridge,
    checkout::{GitCheckout, Unguarded},
    decide::{Decide, PackQuestion, SystemOne},
    host::{Host as _, HostClient},
    inject::{Injector, Process},
    options::Options,
    signal::{Logger, Signal},
    state::State,
    transport::Outbox,
};

const BINARY: &str = "jp-serve-chat";

/// Minimum host protocol version required by this plugin.
///
/// Protocol 17 added `root_key` in `init` and required it on host requests;
/// protocol 14 added `compact`, 11 added `expires_in` on `query`, and 9 added
/// in-turn `interrupt` replies.
const REQUIRED_PROTOCOL: u32 = 17;

/// Embedded plugin manifest read by `jp` for binary discovery.
///
/// `protocol` must match `REQUIRED_PROTOCOL`.
pub static MANIFEST: &str = jp_plugin::manifest!(
    protocol: 17,
    description: "Relay chat messages to JP turns and send the answers back",
    command: ["serve", "chat"],
);

/// CLI `--help` output, also printed when the binary is invoked directly.
pub const HELP_TEXT: &str = "\
Relay messages from a chat app to JP turns and send the answers back.

Usage: jp serve chat

Runs until stopped. Every message from a configured sender in a configured
chat becomes a turn run by `jp` under the configured persona, and the turn's
final answer is sent back to the chat. Messages from other chats are dropped
before the bridge reads them.

Configuration (`plugins.command.serve-chat.options`):

  persona                 Configuration every turn runs under (passed via --cfg).
  cfg                     Extra --cfg overrides applied after `persona`.
  admin                   Key in `people` notified when the bridge pauses.
  rollover                `daily`, or the weekday a new conversation starts on.
  conversation_ttl        How long a conversation is kept. Default: 7d (14d weekly).
  signal.account          Signal account to run as. Required.
  signal.account_id       Account UUID (ACI) used to recognize mentions and replies.
  signal.command          `signal-cli` executable. Default: signal-cli.
  signal.attachments_dir  Directory where `signal-cli` saves attachments.
  signal.ignore_attachments
                          Skip downloading attachments. Default: false.
  decide                  Pre-turn classifier (`url`, `model`, `api_key_env`
                          [default JEV_API_KEY; empty for no token], `threshold`
                          [default 0.5], `instructions`). Classifies each message
                          as `answer`, `ignore`, `new_conversation`, or `compact`.
  compact                 Compaction rules for \"@bot compact\" (`from`, `to`, and
                          `reasoning`, `tool_calls`, or `summary`). Default: strip
                          reasoning and tool calls from turns 2 to -2.
  people.<key>            Allowed sender (`name` and `signal` number or UUID).
  chats.<key>             Served chat: `group = \"<group ID>\"`, or
                          `direct = \"<key in people>\"`. At least one required.
  checkout.enabled        Lock, pull, and check the git checkout. Default: true.
  checkout.writable       Directories a turn may modify.
                          Default: docs/ticket, docs/rfd, docs/wiki.
  checkout.pull_interval  How often to pull when idle. Default: 5m.

Turns leave uncommitted changes in the working tree. Pull them into a review
worktree with `just chat-take` (which locks `git rev-parse --git-path
jp-serve-chat.lock`); the bridge resumes pulling once the working tree is
clean.";

/// How many received chat messages can wait for the bridge before the
/// transport's reader blocks.
const INBOUND_CAPACITY: usize = 64;

/// Run one plugin session over `stdin` and `stdout`.
///
/// Answers `describe` and exits, or handles `init` by running the bridge until
/// the host requests shutdown or the transport exits.
pub fn run(
    mut stdin: impl BufRead + Send + 'static,
    stdout: impl Write + Send + 'static,
) -> Result<(), String> {
    let client = HostClient::new(stdout);

    let init = match stdio::read(&mut stdin, BINARY)? {
        HostToPlugin::Describe => {
            let describe = stdio::describe_response(
                MANIFEST,
                "serve-chat",
                env!("CARGO_PKG_VERSION"),
                HELP_TEXT,
            )?;
            return client.send(&PluginToHost::Describe(describe));
        }
        HostToPlugin::Init(init) => init,
        other => return Err(format!("expected init or describe, got: {other:?}")),
    };

    match jp_plugin::ready(REQUIRED_PROTOCOL, init.version) {
        Ok(ready) => client.send(&PluginToHost::Ready(ready))?,
        Err(exit) => return client.send(&PluginToHost::Exit(exit)),
    }
    if init.tool.is_some() {
        return client.exit(1, Some("`jp serve chat` serves no tools.".to_owned()));
    }
    match init.args.first().map(String::as_str) {
        None => {}
        Some("-h" | "--help") => {
            client.print(HELP_TEXT);
            return client.exit(0, None);
        }
        Some(other) => {
            return client.exit(
                2,
                Some(format!(
                    "`jp serve chat` takes no arguments, got `{other}`."
                )),
            );
        }
    }

    let client = client.in_root(&init.workspace.root_key);
    let shutdown = client.listen(stdin)?;
    match serve(&init, &client, shutdown) {
        Ok(()) => client.exit(0, None),
        Err(reason) => client.exit(1, Some(reason)),
    }
}

fn serve(
    init: &InitMessage,
    client: &HostClient,
    shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    let options = Options::read(&init.options)?;
    let decider = decider(&options)?;
    let state = State::open(&state_dir(init)?)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("jp-serve-chat")
        .build()
        .map_err(|error| format!("failed to start the async runtime: {error}"))?;

    runtime.block_on(async {
        let (inbound_tx, inbound) = mpsc::channel(INBOUND_CAPACITY);
        let log_client = client.clone();
        let log: Logger =
            Arc::new(move |level, message, data| log_client.log_with(level, message, data));
        let (signal, _process) =
            Signal::spawn(&options.signal, options.served.clone(), log, inbound_tx)?;
        let outbox: Arc<dyn Outbox> = signal;

        let chats = options.served.count();
        let people = options.people.len();
        client.print(&format!(
            "Relaying Signal messages to {} in {chats} {} for {people} {}.",
            options.signal.account,
            if chats == 1 { "chat" } else { "chats" },
            if people == 1 { "person" } else { "people" }
        ));
        client.log_with(
            Level::INFO,
            "Using state directory.",
            fields([("path", state_dir(init)?.as_str().into())]),
        );

        let injector = options.inject.clone().map(|inject| {
            let runner = Arc::new(Process::new(init.workspace.root.clone()));
            Arc::new(Injector::new(inject, runner))
        });

        if !options.checkout.enabled {
            let clock = Arc::new(SystemClock);
            let bridge = Bridge::new(client.clone(), outbox, Unguarded, options, state, clock);
            return bridge
                .with_decider(decider)
                .with_injector(injector)
                .run(inbound, shutdown)
                .await;
        }

        let checkout = GitCheckout::open(&init.workspace.root, options.checkout.writable.clone())?;
        let clock = Arc::new(SystemClock);
        let bridge = Bridge::new(client.clone(), outbox, checkout, options, state, clock);
        bridge
            .with_decider(decider)
            .with_injector(injector)
            .run(inbound, shutdown)
            .await
    })
}

/// Build the [`Decide`] client from `options.decide`, reading its bearer token
/// from the environment variable named by `decide.api_key_env` (if set).
fn decider(options: &Options) -> Result<Option<Arc<dyn Decide>>, String> {
    let Some(decide) = &options.decide else {
        return Ok(None);
    };
    let token = match &decide.api_key_env {
        None => None,
        Some(name) => Some(
            env::var(name)
                .ok()
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "`decide` is configured, but the environment variable `{name}` holds no \
                         API token. Set `decide.api_key_env = \"\"` for a server that needs none."
                    )
                })?,
        ),
    };

    let packs = options.inject.as_ref().and_then(PackQuestion::new);

    Ok(Some(Arc::new(SystemOne::new(
        decide.clone(),
        token,
        packs,
    )?)))
}

/// Directory where the bridge persists its chat-to-conversation mapping.
///
/// Stored in JP's user data directory outside the workspace checkout so state
/// updates never dirty the git working tree.
fn state_dir(init: &InitMessage) -> Result<Utf8PathBuf, String> {
    if let Some(dir) = &init.paths.user_workspace {
        return Ok(dir.join("serve-chat"));
    }
    if let Some(dir) = &init.paths.user_data {
        return Ok(dir.join("serve-chat").join(&init.workspace.id));
    }

    Err("JP reported no user data directory to keep the bridge's state in.".to_owned())
}

/// Acquire `mutex`, recovering the guard if a previous holder panicked.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
