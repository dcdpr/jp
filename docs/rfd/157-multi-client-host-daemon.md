# RFD 157: Multi-Client Host Daemon

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 114], [RFD 152]
- **Required by**: [RFD 158]
- **Summary**: Runs turns and workspace operations in a local Host daemon shared
  across concurrent CLI, web, chat, and remote clients.

## Summary

`jp` separates turn orchestration (`HostService`) from terminal presentation so
the same application core runs either embedded in-process (the default for
ordinary local `jp query` invocations) or inside a user-local Host daemon (`jp
host serve`) listening on a local IPC endpoint (`host.sock`).
Multiple frontends (`jp query --detach`, `jp query --daemon`, `jp conversation
attach`, `jp serve web`, `jp serve chat`, and clients connected through `jp host
connect`) attach to a running Host concurrently, sharing live turn streams,
single-controller prompt handoffs, conversation locks, and the MCP server pool.

## Motivation

Running `jp query` in a terminal and `jp serve web` in a browser starts two
separate `jp` processes with no shared live state:

- **No cross-client live visibility or prompts.** A turn started in a terminal
  is invisible to `jp serve web` until complete events flush to disk and the
  1-second browser poll picks them up.
  A turn started from `jp serve web` or `jp serve chat` runs with
  `Printer::sink()` and `interactive = false`, so `run = "ask"` tools execute
  without confirmation and user-targeted inquiries take non-interactive
  fallbacks (`T-1hetcnt`).
- **No mid-turn detach.** Closing a terminal window or losing an SSH connection
  kills the `jp query` process, dropping the in-flight LLM HTTP stream and
  terminating running tool subprocesses.
  Pressing `Ctrl+Z` suspends the process rather than letting the turn continue
  in the background.
- **Inverted parent-child topology.** Under [RFD 072], `jp` is always the parent
  process speaking over the `stdin` and `stdout` of a single child plugin.
  External clients (a second terminal tab, the native macOS app in [RFD 099], or
  a remote CLI over SSH) cannot connect to that running Host.
- **Per-query servers cannot serve multi-turn frontends.** [RFD 027] proposes
  spawning one hidden `jp _serve` daemon per query.
  A per-query process exits when its turn finishes, so it cannot list
  workspaces, create conversations for a browser or phone, or keep MCP servers
  warm across turns ([RFD 113]).

## Design

### User-facing behavior

By default, an ordinary local `jp query` runs `HostService` embedded in-process
over an in-memory stream so tool and MCP subprocesses inherit the invoking
shell's environment (`PATH`, `direnv` or `nix develop` toolchains, and provider
or MCP environment variables):

```sh
$ jp query "Refactor the auth module"
# Runs HostService embedded in-process with the current shell environment.
```

Passing `--detach` or `--daemon` (or opting into daemon routing in user-global
configuration) runs the turn on the user-local Host daemon (`host.sock`),
auto-starting it on demand if none is listening.
On a daemon-backed turn, pressing `Ctrl+Z` detaches the terminal client without
interrupting the turn, and `--detach` starts a turn without staying attached:

```sh
$ jp query --detach "Run cargo test across the workspace"
Detached: jp-c17528832001

$ jp conversation ls
jp-c17528832001   Run cargo test across the workspace   running

# If a tool with run = "ask" requests approval while no controller is attached:
$ jp conversation ls
jp-c17528832001   Run cargo test across the workspace   waiting-for-input (tool_approval)

$ jp conversation attach jp-c17528832001
# Atomically loads missed events and buffered deltas, claims turn control,
# displays the open approval prompt, and resumes live streaming once answered.
```

Multiple frontends (such as a terminal and `jp serve web`) can observe a
daemon-backed turn at the same time, while at most one frontend holds active
control to answer prompts or interrupt the turn.
Any interactive observer can explicitly take control (`jp conversation attach
--control`, or a "Take control" action in the browser), revoking control from
the previous client and receiving the open prompt.

`jp conversation kill [<target>]` stops an active turn on the Host cleanly.

A built-in `jp host` command group manages the daemon and exposes a standard-I/O
bridge to it:

| Command           | Behavior                                                     |
| ----------------- | ------------------------------------------------------------ |
| `jp host serve`   | Run the Host in the foreground with idle exit disabled, for  |
|                   | `launchd`, `systemd`, or an always-on machine.               |
| `jp host connect` | Bridge `stdin` and `stdout` to `host.sock`, starting an      |
|                   | on-demand Host when absent unless `--no-autostart` is set.   |
|                   | Used by SSH tunnels and external process clients.            |
| `jp host status`  | Print the Host PID, build version, open checkouts, active    |
|                   | turns, and leased MCP servers.                               |
| `jp host stop`    | Request graceful shutdown of active turns and exit the Host. |

### Host process and endpoint lifecycle

One Host daemon serves one user data directory (`$XDG_DATA_HOME/jp/`).
Inside the process, `HostService` owns one `CliCtx` (including the process-wide
MCP server lease pool from [RFD 113], keyed by execution environment identity in
addition to server ID, configuration, and spawn directory) and the lazy
`(WorkspaceId, Utf8PathBuf) -> WorkspaceCtx` registry from [RFD 114].
Whether `HostService` runs embedded in `jp query` or inside `jp host serve` has
no effect on which execution environment a checkout uses to run tools.

```text
+---------------------------+  host.sock (local IPC)  +------------------------+
| jp query --daemon/--detach| ----------------------> | jp host serve          |
| jp conversation attach    |                         |                        |
+---------------------------+                         |  CliCtx (MCP pool)     |
                                                      |  WorkspaceCtx registry |
+---------------------------+  host.sock              |  TurnBroker per turn   |
| jp serve web / serve chat | ----------------------> |                        |
+---------------------------+                         +------------------------+
                                                                  ^
+---------------------------+  stdio   +-----------------+        |
| external / SSH client     | -------> | jp host connect | -------+
+---------------------------+          +-----------------+
```

#### Endpoint paths and permissions

On Unix, the Host listens on a Unix domain socket at
`$XDG_DATA_HOME/jp/host.sock` inside a `0700` directory with `0600` socket
permissions.
On Windows, it listens on a named pipe restricted by ACL to the current user
SID.
The Host opens no TCP port and includes no HTTP or network authentication stack.
Because any caller able to connect to `host.sock` can start turns and read
conversations as the Host user, isolated tool sandboxes, containers, and VMs
must never mount or expose `host.sock`.

#### Race-free startup

Starting or auto-starting the Host acquires an exclusive lock on
`$XDG_DATA_HOME/jp/host.lock` via `jp_lock`.
When `host.sock` is absent or refuses connections, a client acquires `host.lock`
and re-checks `host.sock`.
If no Host is listening, the client spawns a detached `jp host serve
--idle-timeout <duration>` process, waits for a readiness signal on an inherited
pipe, releases `host.lock`, and connects.

#### Idle vs. persistent lifetime

An on-demand Host exits automatically when attached clients, active turns, and
leased MCP servers remain at zero for the configured idle timeout (default: 5
minutes).
`jp host serve` started explicitly without `--idle-timeout` stays running until
`jp host stop` or `SIGINT`/`SIGTERM`.

#### Version negotiation and build digests

`connect` and `ready` exchange the Host protocol version range and an
informational `jp` build digest:

- **Protocol version governs compatibility.** The Host selects the highest
  mutually supported protocol version, or replies `exit` naming the mismatch.
- **No silent execution fallback.** Build digests are reported in `jp host
  status` and surfaced as a `chrome` notice when a client and a running Host
  come from different builds, never as a trigger to silently reroute a
  daemon-targeted command to local in-process execution.

### Client-to-Host protocol

The protocol is newline-delimited JSON (NDJSON) over any bidirectional byte
stream (`AsyncRead + AsyncWrite`).
Unlike [RFD 072], where the Host spawns a child and sends `init`, the client
initiates the connection:

| Direction | Message      | Purpose                                                   |
| --------- | ------------ | --------------------------------------------------------- |
| -> Host   | `connect`    | Supported protocol versions, build digest, client name,   |
|           |              | prompt capabilities (`can_prompt`, `supports_secrets`),   |
|           |              | and optional durable client `session_id`.                 |
| <- Host   | `ready`      | Selected protocol version, Host build digest, and         |
|           |              | persistent vs. on-demand mode.                            |
| <- Host   | `exit`       | Connection refused (incompatible protocol version),       |
|           |              | with a user-facing `reason`.                              |
| -> Host   | `<request>`  | Correlated workspace, conversation, or turn request       |
|           |              | carrying `id: RequestId`.                                 |
| <- Host   | `<response>` | Correlated response echoing `id` (or `error` naming       |
|           |              | `id` and an error code).                                  |
| <- Host   | `turn_event` | Asynchronous push carrying `turn_id`, `seq`,              |
|           |              | `conversation`, and a `TurnToFrontend` or control notice. |
| -> Host   | `to_turn`    | Controller input carrying `turn_id`, `control_token`,     |
|           |              | and a `FrontendToTurn` message ([RFD 152]).           |

#### Workspace and conversation operations

Workspace-scoped requests carry `WorkspaceRef { id, root }` ([RFD 114]) and
reuse the data payloads of `jp_plugin::message`, adding the operations required
by built-in CLI commands so no client accesses storage files directly:

- **Discovery and config:** `list_workspaces`, `read_config`, `list_configs`.
- **Conversation reads:** `list_conversations` (including live turn state:
  `idle`, `running`, or `waiting_for_input { prompt_kind }`), `read_events`.
- **Conversation mutations:** `create_conversation`, `fork_conversation`,
  `archive_conversation`, `unarchive_conversation`, `remove_conversation`,
  `set_title`, `edit_labels`, `compact`, `summarize`, `set_config`,
  `edit_attachments`.
- **Drafts and sessions:** `read_draft`, `write_draft`, `get_session_target`,
  `set_session_target` (keyed by the connection `session_id`, following [RFD
  020], [RFD 087], and [RFD 130]).

Mutating operations acquire the exclusive `ConversationLock`
(`Workspace::lock_conversation`), which refreshes conversation state from disk
under the lock so out-of-band CLI edits are never overwritten by stale cache
entries.
Read operations on idle conversations revalidate from storage without taking the
exclusive lock, whereas reads of a conversation with an active turn in this Host
are served from `TurnBroker`'s live in-memory state without contending on the
turn's held `ConversationLock`.

#### Typed query inputs

[RFD 113] Phase 3 removes raw `cfg: Vec<String>` from plugin `query` requests
because CLI string parsing conflates key-value assignments, named load-path
files, client-local file paths, and reset keywords.
`StartTurnRequest` replaces that string list with typed config directives and
explicit attachment inputs:

```rust
pub struct StartTurnRequest {
    /// Target workspace and checkout on the Host.
    pub workspace: WorkspaceRef,

    /// Optional workspace-relative working directory inside `workspace.root`
    /// (using `/` separators) so `ExecutionContext::config_cwd` loads nested
    /// `.jp.toml` files when invoked from a subdirectory.
    pub rel_cwd: Option<RelativePathBuf>,

    /// Existing conversation ID, or `NewConversation` parameters (optional
    /// title, local-only projection flag, expiration duration).
    pub target: TurnTarget,

    /// Optional `last_root` precondition checked under the conversation lock
    /// before updating `metadata.local.json` (RFD 114).
    pub expected_last_root: Option<LastRoot>,

    /// User prompt text for the opening `ChatRequest`.
    pub content: String,

    /// Optional `--replay` / `--no-edit` trim target applied under the lock
    /// when the turn commits its opening request.
    pub replay_from: Option<EventId>,

    /// Ordered configuration overrides layered onto the conversation in
    /// declaration order, recorded as config deltas per RFD 141.
    pub cfg: Vec<ConfigDirective>,

    /// Attachments added for this turn.
    pub attachments: Vec<AttachmentInput>,

    /// Optional JSON Schema for structured output (`jp query --schema`).
    pub schema: Option<Map<String, Value>>,

    /// Whether this turn may emit interactive prompts (`false` under
    /// `--no-interactive`, RFD 049).
    pub interactive: bool,

    /// Whether to subscribe the calling connection to this turn immediately
    /// as its initial controller (`false` under `--detach`).
    pub attach: bool,
}

pub enum ConfigDirective {
    /// A `key=value` or `key:=json` assignment applied via `AssignKeyValue`.
    Assign(KvAssignment),

    /// A named config resolved by the Host against `config_load_paths` in the
    /// target checkout (user-global, workspace, user-workspace).
    Named(String),

    /// A pre-loaded partial config (with relative `extends` already resolved by
    /// the client) from a file path on the client filesystem.
    Inline(Box<PartialAppConfig>),

    /// A reset keyword (`NONE` or `WORKSPACE`, RFD 038).
    Reset(ResetKind),
}

pub enum AttachmentInput {
    /// A URI (`file:`, `cmd:`, `http:`, `github:`, `jp:`) resolved by the Host
    /// inside the target checkout.
    Declared(Url),

    /// Pre-resolved content uploaded by the client (piped stdin, browser or
    /// mobile file upload, or a file outside the workspace), recorded directly
    /// on the opening `ChatRequest`.
    Uploaded {
        /// Canonical declaration recorded in the request resource metadata.
        declaration: String,
        /// Snapshot payload read by the client.
        resource: Resource,
    },
}
```

#### Turn startup sequence

Because turn preparation can emit prompts such as `Prompt::PluginApproval`
before the opening `ChatRequest` is persisted ([RFD 152]), `start_turn` returns
turn control to the caller before preparation begins:

1. Validate `StartTurnRequest` and the target checkout.
2. Create or open the target conversation and acquire its `ConversationLock`.
3. Register `TurnBroker` (assigning `turn_id` and, when `attach: true` and
   `can_prompt: true`, attaching the caller and minting its `control_token`).
4. Return `StartTurnResponse { conversation_id, turn_id, control_token,
   snapshot_seq, style }` to the caller (including the turn's resolved
   `StyleConfig` so remote frontends apply conversation-pinned display
   settings).
5. Run turn preparation and the turn loop asynchronously, streaming `turn_event`
   messages through `TurnBroker` and scheduling background title generation and
   turn summaries through `TaskHandler` when creating an untitled conversation.
6. Emit `TurnToFrontend::Ended` as the final `turn_event`, release
   `ConversationLock`, and retire `TurnBroker`.

If the client loses its connection before receiving `StartTurnResponse`, it must
not resubmit `start_turn` automatically (request deduplication is deferred to
future work).

### Multi-client Turn Broker

Each running turn in the Host is managed by a `TurnBroker` that wraps the
`TurnToFrontend` and `FrontendToTurn` channels of the turn loop ([RFD 152]).
Zero, one, or many client connections may observe a `TurnBroker` concurrently,
while at most **one** connection holds active control at a time.

```text
                       +--> Client 1 (Controller: token = 7, answers prompts)
┌───────────┐          |
│ turn loop │ <======> | TurnBroker (seq counter + replay buffer + control token)
└───────────┘          |
                       +--> Client 2 (Observer: live stream + waiting status)
```

#### Atomic `attach_turn` and sequence-numbered replay

`TurnBroker` assigns a monotonically increasing `seq: u64` to every outgoing
message of a turn and maintains the turn's live in-memory state:

- **Live transcript:** Starts from the stored conversation snapshot acquired
  under `ConversationLock` and applies `Appended`, `Inserted`, `Amended`, and
  `Retracted` messages ([RFD 152]) in order.
- **Per-index provisional deltas:** Retains buffered `Delta` parts keyed by
  streaming `index` (`BTreeMap<usize, Vec<PartDelta>>`).
  `Appended { index: Some(i), .. }` and `Discarded { index: Some(i) }` clear
  only slot `i` so concurrently interleaved parts at other indices remain
  intact; `Discarded { index: None }` clears all provisional slots.
- **Activities and prompts:** Retains active `Activity` entries and any open
  `Prompt` (`PromptId -> Prompt`).

`attach_turn` takes the target conversation (or `turn_id`) and a `ControlMode`
(`auto`, `observe`, or `take_control`), and executes atomically inside
`TurnBroker`:

1. Captures the full current live transcript from `TurnBroker` (reflecting all
   prior `Appended`, `Inserted`, `Amended`, and `Retracted` mutations).
2. Captures `TurnSnapshot` at the current `snapshot_seq` (the turn's resolved
   `StyleConfig`, per-`index` provisional `Delta`s, active `Activity` entries,
   and either the open `Prompt` when this connection is an eligible controller
   or a `WaitingForInput` indicator otherwise).
3. Subscribes the connection's bounded outbound queue starting strictly at
   `snapshot_seq + 1` before releasing the broker state, so no message emitted
   during attachment can be missed or duplicated.

Each client connection has a bounded outbound queue so a stalled observer never
blocks the turn loop; a client whose queue overflows is disconnected with a
`Lagged` notice and re-attaches from a fresh atomic snapshot.
Incremental sequence-log replay (`since_seq`) can be added later as a transport
optimization without changing the snapshot model.

#### Single controller, observers, and `take_control` handoff

Allowing multiple clients to submit answers or interrupt menus concurrently
creates races while a user is editing tool arguments in `$EDITOR` or while an
interrupt prompt has paused the provider stream:

- **Controller assignment.** An interactive client (`can_prompt == true`) that
  starts a turn with `attach: true` becomes its initial controller and receives
  a `control_token`.
  On `attach_turn`, `ControlMode::Auto` grants control if the turn has no active
  controller and attaches as an observer otherwise.
  Detaching, disconnecting, or missing heartbeats for 30 seconds (such as when a
  laptop sleeps without closing its socket) releases control without stopping
  the turn.
- **Explicit `take_control` handoff.** Any interactive observer can request
  `ControlMode::TakeControl` (or send `take_control` while observing).
  `TurnBroker` mints a new `control_token` for the requester, sends
  `ControlLost` to the previous controller (which closes any open terminal
  prompt via `jp_inquire`'s `ClosedPrompt` and downgrades that client to an
  observer), and sends any open `Prompt` to the new controller.
- **Token validation.** `to_turn` messages (`Answer`, `Decline`, `Interrupt`,
  and `Act` from [RFD 152]) must carry the active `control_token`.
  Messages carrying a stale token (including a late `$EDITOR` exit from a
  replaced controller) are rejected with a correlated error and never mutate the
  turn.
- **Capability decline.** For any delivered prompt that the active controller
  cannot render, the controller sends `FrontendToTurn::Decline { id }`, and the
  turn resolves that prompt with [RFD 152]'s fail-closed decline rule.

#### Detached prompt waiting and timeouts

When an interactive turn (`interactive: true`) holds an open `Prompt` that has
no eligible active controller (either because no controller is attached, or
because the prompt requires `supports_secrets == true` and the active controller
lacks secret-input support), `TurnBroker` places the turn in `waiting_for_input`
state up to `host.detached_prompt_timeout`:

- For tool-approval, plugin-approval, tool-question, result-review, and
  model-choice prompts, the timeout is configurable and defaults to `1h` (`none`
  waits indefinitely).
  The deadline is fixed when the prompt first becomes unanswerable; disconnects,
  reconnects, or `take_control` handoffs to another ineligible client do not
  reset the timer.
  If the deadline expires without an eligible answer, `TurnBroker` refuses the
  prompted action (never auto-approving).
- For an open interrupt menu prompt (which pauses reading the provider HTTP
  stream), a shorter `60s` timeout stops the turn cleanly before the upstream
  connection drops.
- When `interactive` is `false` (`--no-interactive`), the turn loop emits no
  prompts and applies [RFD 049] `detached` policies immediately.
- Releasing process and lock resources by parking unanswered inquiries durably
  to disk (`T-23cvvws`, [RFD 023]) is left to a separate RFD.

#### Secret prompts

Prompt eligibility for secret inquiries ([RFD 152]) is evaluated separately from
turn control:

- Prompts marked secret are delivered only when the active controller advertised
  `supports_secrets == true` in `connect` (`TerminalPromptBackend` no-echo input
  or secure UI fields).
- If the active controller has `supports_secrets == false` (such as a chat
  bridge), `TurnBroker` never transmits the secret prompt payload to that
  controller; instead, it broadcasts `WaitingForInput` indicating that a
  secret-capable frontend is required and starts the
  `host.detached_prompt_timeout` timer so a capable frontend can take control
  and answer it.
- Secret answers are never logged and are redacted in stored inquiry events
  ([RFD 082]).

### Pipelines and signals

- **Piped stdin and stdout.** In `echo foo | jp query "fix" | head`, the CLI
  client reads piped `stdin` before connecting and sends `TurnToFrontend`
  content to its local `Printer` formatted for its own stdout mode (TTY ANSI,
  piped plain text, or `--format json`).
- **Prompts in pipelines.** `can_prompt` is true when `/dev/tty` is available
  and `--no-interactive` is not set ([RFD 049]), so `jp query | less` still
  prompts on `/dev/tty`.
- **`Ctrl+C` and `Ctrl+Z`.** Pressing `Ctrl+C` causes the terminal client to
  send `FrontendToTurn::Interrupt`, display any interrupt prompt returned by the
  turn loop ([RFD 152]), and escalate per [RFD 092].
  Pressing `Ctrl+Z` sends `detach_turn` and exits cleanly.
- **`SIGPIPE`.** On `SIGPIPE` from a closed downstream pipe, the client sends
  `FrontendToTurn::Act { action: Stop }` before exiting so pipelines terminate
  cleanly by default.
  Passing `--persist-on-sigpipe` detaches instead.

### Convergence with command-plugin frontends

Frontend plugins (`jp-serve-web`, `jp-serve-chat`) connect to `host.sock`
(auto-starting an on-demand Host if none is running) rather than holding an
isolated `Workspace` cache inside a parent `jp` process.
`jp-serve-web` subscribes to `turn_event` streams for open browser tabs (via SSE
or WebSocket) and forwards `Prompt` and `Answer` messages for tool approvals and
inquiries instead of polling `read_events`.

Because `host.sock` can reach every workspace registered for the OS user while
`jp-serve-web` has no HTTP authentication ([RFD 114] Non-Goals), `jp-serve-web`
enforces three boundary rules:

- **Loopback by default, explicit non-loopback acknowledgement:** Listening on a
  non-loopback address is refused unless the user passes an explicit
  acknowledgement flag or plugin option accepting unauthenticated network
  exposure.
- **Single-workspace default, explicit multi-workspace opt-in:** Invoking `jp
  serve web` scopes browser access to the selected launch workspace unless
  multi-workspace access is explicitly enabled via flag or plugin configuration.
- **Per-browser-view controller leases:** Each open browser view that claims
  turn control holds an independent controller identity (or virtual client
  session) rather than sharing one server-wide token, so closing a browser tab
  releases turn control without waiting for the `jp-serve-web` process to exit.

Single-workspace command plugins (`jp ticket`, `jp rfd`, `jp wiki`, `jp review`)
use [RFD 072] child-process stdio dispatch.

### Crate boundary

`HostService`, `TurnBroker`, and the Client-to-Host protocol types depend on
`jp_turn`, `jp_workspace`, `jp_config`, `jp_conversation`, `jp_llm`, `jp_mcp`,
and `jp_task`, and must not depend on terminal crates (`jp_printer`,
`jp_inquire`, `jp_md`, `jp_term`, or `jp_editor`).
Phase 1 introduces `HostService` behind a terminal-free module boundary inside
`jp_cli`; once [RFD 113] Phase 2 finishes decoupling CLI commands from `Ctx`,
`HostService` and `TurnBroker` extract into a standalone `jp_host` crate (the
application-layer crate anticipated by [RFD 113]), leaving `jp_cli` responsible
only for CLI parsing, the terminal frontend, and the `jp host` subcommands.

## Drawbacks

### Embedded queries cannot detach mid-turn without opting into the daemon

Because plain local `jp query` runs `HostService` embedded in-process by default
to preserve per-shell environments, a user can only `Ctrl+Z` detach or observe a
turn from `jp serve web` when the turn runs on `host.sock` (via `--daemon`,
`--detach`, `jp host serve`, or opting into local daemon routing in user-global
config).

### Daemon-backed turns use the daemon's OS environment

Turns executed inside `jp host serve` inherit the OS environment variables
(`PATH`, provider `api_key_env`, and MCP `variables` in `jp_mcp::Client`) of the
daemon process rather than per-terminal shell variables exported after the
daemon started.

### Held resources during detached prompt waits

Waiting up to `host.detached_prompt_timeout` for a controller keeps
`ConversationLock` and any leased MCP servers open until a controller answers,
the timeout expires, or the user runs `jp conversation kill`.
`jp conversation ls` and `jp host status` surface `waiting-for-input` turns
explicitly so held locks are visible.

## Alternatives

### Auto-start `host.sock` for every foreground `jp query`

Every `jp query` could auto-start and connect to the user-local `host.sock`
daemon by default, making mid-turn `Ctrl+Z` detach and cross-frontend live
inspection universal without opt-in.
Rejected as the unconfigured default because `jp_llm` and `jp_mcp::Client`
resolve `PATH`, `direnv` / `nix develop` toolchains, `api_key_env`, and MCP
server `variables` from the Host process environment: a second terminal in
another project directory connecting to a daemon spawned by the first terminal
would run tools under the wrong environment.
Users who want universal daemon-backed local queries can opt in through
user-global host routing once their daemon environment is configured.

### First-answer-wins prompt broadcast instead of a single controller

`TurnBroker` could broadcast interactive prompts to every attached client and
accept whichever answer arrives first.
Rejected because a user editing tool arguments in `$EDITOR` on one client can
have the unedited call approved underneath them from another surface, and an
automated bridge declining or answering prompts competes with an active human.

### Lock out other clients with `Busy` while a controller is connected

The Host could refuse control transfers until the existing controller
disconnects or times out.
Rejected because a user who walks away from an awake desktop terminal could not
take over and approve a pending prompt from their browser or phone without
returning to the desktop first.
Explicit `take_control` handoff with `control_token` rotation avoids concurrent
races without locking the user out.

### One server process per query ([RFD 027])

[RFD 027] proposes spawning a dedicated `jp _serve` daemon per query that exits
when the turn finishes.
A per-query daemon cannot list workspaces, start new conversations for a browser
or mobile client, or share warm MCP server leases across turns ([RFD 113]).
Accepting this RFD abandons [RFD 027].

### An external `jp-serve-api` command plugin owning client multiplexing

`jp` could stay a single-pipe parent process ([RFD 072]) and delegate socket
listening and multi-client brokering to an official command plugin.
Rejected because local `--detach`, `--daemon`, and `jp conversation attach` are
core CLI workflows that must work without installing an external server plugin,
and funneling multiple clients through one newline-JSON child pipe forces the
plugin to duplicate turn replay buffering and controller arbitration.

### PTY proxy (`abduco` / `tmux` model)

Proxy raw terminal bytes over a Unix socket.
Rejected on the same grounds as [RFD 027] and [RFD 152]: web, chat, `--format
json`, and native UIs require typed events and typed prompts rather than ANSI
byte streams.

## Non-Goals

- **Network listeners or login authentication in `jp` core.** `host.sock` is
  strictly user-local IPC, and `jp host connect` uses standard I/O.
  Cross-machine transport (such as SSH) and browser/mobile HTTP gateways belong
  outside core.
- **Cross-machine CLI targeting and checkout matching.** Routing a `jp` CLI on
  one machine to a `jp host` on another machine (skipping local config
  resolution and matching checkouts across filesystems) belongs in a separate
  RFD building on `jp host connect`.
- **Execution sandboxing in VMs or containers.** The Host executes tools in the
  configured execution environment of the target checkout.
  Isolating tool and MCP processes inside a VM or container is separate work
  below `HostService`.

## Risks and Open Questions

### Sizing `detached_prompt_timeout` and heartbeat intervals

The `1h` default for `host.detached_prompt_timeout`, the `60s` paused-stream
interrupt timeout, and the `30s` controller heartbeat window need validation
against real laptop-sleep and mobile-handoff workflows.

### HTTP authentication for network-exposed web frontends

The loopback default, explicit multi-workspace opt-in, and non-loopback
acknowledgement rules limit accidental exposure of `jp-serve-web`, while full
HTTP user authentication for untrusted networks remains future work outside `jp`
core ([RFD 114]).

### Overlap with RFD 026

[RFD 026] proposes extracting the turn loop into `jp_agent` with `Printer`,
`PromptBackend`, and `&mut dyn ConversationStore` in its signature.
[RFD 152] replaces `Printer` and `PromptBackend` with `jp_turn`, and `jp_host`
extracts turn orchestration and conversation locking above `jp_turn`.
Before [RFD 026] is accepted or built, it must either be abandoned in favor of
[RFD 152] and `jp_host`, or narrowed to a pure `jp_turn`-based turn-loop crate
beneath `jp_host`.

### Windows named-pipe security descriptors

Unix `0700` directory permissions enforce same-user access portably through
`std::os::unix::fs::PermissionsExt`, whereas Windows named pipes default to
broader read access unless created with an explicit DACL restricting access to
the owner SID.
The Windows IPC listener must set an explicit owner-only security descriptor and
test cross-user rejection.

## Implementation Plan

Each phase can merge independently.

### Phase 1: Embedded `HostService` in-process

Implement `HostService` and `TurnBroker` over `AsyncRead + AsyncWrite` streams
using [RFD 113], [RFD 114], and [RFD 152], and wire default in-process `jp
query` through an in-memory stream pair.
Existing CLI behavior, shell environment inheritance, and tests pass unchanged.
Depends on [RFD 113], [RFD 114], and [RFD 152].

### Phase 2: `jp host` daemon, `host.sock`, `--daemon`, and `jp host connect`

Add the platform IPC listener (`host.sock` / named pipe), `host.lock` race-free
startup, idle timeout, protocol version negotiation, `--daemon` on `jp query`,
and the `jp host serve`, `connect`, `status`, and `stop` subcommands.
Depends on Phase 1.

### Phase 3: Detach, atomic attach, controller handoff, and kill

Add `--detach`, `Ctrl+Z` detach on daemon-backed turns, `jp conversation attach`
(with atomic full-transcript + per-`index` `TurnSnapshot` replay, `--control`
handoff, and `--tail`), `jp conversation kill`, and live `running` /
`waiting-for-input` status in `jp conversation ls`.
Retire [RFD 027] as Abandoned upon acceptance.
Depends on Phase 2.

### Phase 4: `jp-serve-web` and `jp-serve-chat` on `host.sock`

Migrate `jp-serve-web` and `jp-serve-chat` to connect to `host.sock` and consume
`turn_event` streams, observer views, and `take_control` / `Prompt` / `Answer`
messages (resolving `T-1hva7by` and `T-1hetcnt`).
Extract `jp_host` once [RFD 113] Phase 2 completes, and add the `Host` glossary
entry to `W-00dxybd` (distinguishing it from `MCP Host`).
Depends on Phases 2 and 3.

## References

- [RFD 020]: Parallel Conversations; per-session active conversation mappings
  and conversation locks.
- [RFD 023]: Resumable Conversation Turns (`IncompleteTurn` persistence).
- [RFD 026]: Agent Loop Extraction; superseded or narrowed beneath `jp_host`.
- [RFD 027]: Client-Server Query Architecture; the single-query IPC server
  design abandoned by this RFD.
- [RFD 038]: Config Reset Keywords (`NONE` and `WORKSPACE`).
- [RFD 049]: Non-Interactive Mode and Detached Prompt Policy.
- [RFD 072]: Command Plugin System; existing `jp_plugin::message` operations.
- [RFD 082]: Unified Inquiry Event Recording and secret redaction.
- [RFD 087]: Session-Scoped Active Workspace.
- [RFD 092]: Predictable and Responsive Interrupt Escalation.
- [RFD 099]: Native macOS App; notes the parent-child inversion of [RFD 072] for
  standalone UI clients.
- [RFD 113]: Context Decomposition for Invocation and Workspace Scope.
- [RFD 114]: Plugin Workspace Scope and Addressing (`WorkspaceRef`,
  `list_workspaces`, and `last_root`).
- [RFD 130]: Session Record Retention and Read Surface (unknown-liveness session
  retention).
- [RFD 141]: Conversations Resolve from Their Stored Config.
- [RFD 152]: Frontend-Neutral Turn Loop (`TurnToFrontend` and `FrontendToTurn`).
- `T-1hva7by` and `T-1hetcnt`: Interactive prompt forwarding for delegated
  plugin turns.
- `T-23cvvws`: Durable parking of unanswered prompts for later turn resumption.
- `prepare_turn` in `crates/jp_cli/src/cmd/plugin/dispatch.rs` and
  `crates/jp_plugin/src/message.rs`: Host message loop and wire payloads.

[RFD 020]: 020-parallel-conversations.md
[RFD 023]: 023-resumable-conversation-turns.md
[RFD 026]: 026-agent-loop-extraction.md
[RFD 027]: 027-client-server-query-architecture.md
[RFD 038]: 038-config-reset-keywords.md
[RFD 049]: 049-non-interactive-mode-and-detached-prompt-policy.md
[RFD 072]: 072-command-plugin-system.md
[RFD 082]: 082-unified-inquiry-event-recording.md
[RFD 087]: 087-session-scoped-active-workspace.md
[RFD 092]: 092-predictable-and-responsive-interrupt-escalation.md
[RFD 099]: 099-native-macos-app-for-browsing-conversations.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
[RFD 114]: 114-plugin-workspace-scope-and-addressing.md
[RFD 130]: 130-session-record-retention-and-read-surface.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
[RFD 158]: 158-remote-host-targeting-and-thin-cli-client.md
