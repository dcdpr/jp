# RFD 157: Multi-Client Host Daemon

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 114], [RFD 152]
- **Summary**: Runs turns and workspace operations in a local Host daemon shared
  across concurrent CLI, web, chat, and remote clients.

## Summary

`jp` executes turns and workspace mutations through a user-local Host daemon
(`jp host serve`) listening on a local IPC endpoint (`host.sock`).
Multiple frontends (terminal CLI invocations, `jp serve web`, `jp serve chat`,
and clients connected through `jp host connect`) attach to the same Host
concurrently, sharing live turn streams, interactive prompts, conversation
locks, and the MCP server pool.
Foreground `jp query` auto-starts the Host on demand and attaches as a client,
unifying foreground queries, `--detach`, `Ctrl+Z` detach, and `jp conversation
attach` behind one execution path.

## Motivation

Running `jp query` in a terminal and `jp serve web` in a browser starts two
separate `jp` processes with no shared live state:

- **No cross-client live visibility or prompts.** A turn started in a terminal
  is invisible to `jp serve web` until complete events flush to disk and the
  browser's 1-second poll picks them up.
  A turn started from `jp serve web` or `jp serve chat` runs with
  `Printer::sink()` and `interactive = false` (`prepare_turn` in
  `crates/jp_cli/src/cmd/plugin/dispatch.rs`), so `run = "ask"` tools execute
  without confirmation and user-targeted inquiries take non-interactive
  fallbacks (`T-1hetcnt`).
- **No mid-turn detach.** Closing a terminal window, losing an SSH connection,
  or pressing `Ctrl+Z` kills the `jp query` process, dropping the in-flight LLM
  HTTP stream and terminating running tool subprocesses.
- **Inverted parent-child topology.** Under [RFD 072], `jp` is always the parent
  process speaking over a single child plugin's `stdin` and `stdout`.
  External clients (a second terminal tab, [RFD 099]'s native macOS app, or a
  remote CLI over SSH) cannot connect to that running Host.
- **Per-query servers cannot serve multi-turn frontends.** [RFD 027] proposes
  spawning one hidden `jp _serve` daemon per query.
  A per-query process exits when its turn finishes, so it cannot list
  workspaces, create conversations for a browser or phone, or keep MCP servers
  warm across turns ([RFD 113]).

## Design

### User-facing behavior

Ordinary foreground queries keep their existing CLI behavior while running
through the local Host daemon:

```sh
$ jp query "Refactor the auth module"
# Auto-starts the local Host if none is listening, attaches, streams output,
# and renders tool approval and inquiry prompts on the terminal.
```

Pressing `Ctrl+Z` detaches the terminal client without interrupting the turn,
and `--detach` starts a turn without staying attached:

```sh
$ jp query --detach "Run cargo test across the workspace"
Detached: jp-c17528832001

$ jp conversation ls
jp-c17528832001   Run cargo test across the workspace   running

# If a tool with run = "ask" requests approval while no client is attached:
$ jp conversation ls
jp-c17528832001   Run cargo test across the workspace   waiting-for-input (tool_approval)

$ jp conversation attach jp-c17528832001
# Replays buffered partial output, displays the open approval prompt, and
# resumes live streaming once answered.
```

Any other connected frontend (such as `jp serve web`) sees the same live stream
and can answer the same open prompt; once answered there, every other attached
client dismisses the prompt and continues streaming.

`jp conversation kill [<target>]` stops an active turn on the Host cleanly.
`jp query --no-daemon` runs the same `HostService` in-process over an in-memory
stream with no socket and no background process, for test harnesses and
restricted sandboxes that forbid local sockets.

A built-in `jp host` command group manages the daemon and exposes a standard-I/O
bridge to it:

| Command           | Behavior                                                     |
| ----------------- | ------------------------------------------------------------ |
| `jp host serve`   | Run the Host in the foreground until stopped (`launchd`,     |
|                   | `systemd`, or an always-on machine), disabling idle exit.    |
| `jp host connect` | Bridge `stdin` and `stdout` bytes to `host.sock` (starting   |
|                   | an on-demand Host when absent unless `--no-autostart` is     |
|                   | set). Used by SSH tunnels and external process clients.      |
| `jp host status`  | Print the Host PID, build version, open checkouts, active    |
|                   | turns, and leased MCP servers.                               |
| `jp host stop`    | Request graceful shutdown of active turns and exit the Host. |

### Host process and endpoint lifecycle

One Host daemon serves one user data directory (`$XDG_DATA_HOME/jp/`).
Inside the process, `HostService` owns one `CliCtx` (including the process-wide
MCP server lease pool from [RFD 113]) and the lazy `(WorkspaceId, Utf8PathBuf)
-> WorkspaceCtx` registry from [RFD 114].

```text
+-------------------+      host.sock (local IPC)      +------------------------+
| jp query / attach | ------------------------------> | jp host serve          |
+-------------------+                                 |                        |
                                                      |  CliCtx (MCP pool)     |
+-------------------+      host.sock                  |  WorkspaceCtx registry |
| jp serve web/chat | ------------------------------> |  TurnBroker per turn   |
+-------------------+                                 +------------------------+
                                                                  ^
+-------------------+   stdio    +-----------------+  host.sock   |
| external / SSH    | ---------> | jp host connect | -------------+
+-------------------+            +-----------------+
```

- **Endpoint paths and permissions.** On Unix, the Host listens on a Unix domain
  socket at `$XDG_DATA_HOME/jp/host.sock` inside a `0700` directory with `0600`
  socket permissions.
  On Windows, it listens on a named pipe restricted by ACL to the current user
  SID.
  The Host opens no TCP port and includes no HTTP or network authentication
  stack.
- **Race-free startup.** Starting or auto-starting the Host acquires an
  exclusive lock on `$XDG_DATA_HOME/jp/host.lock` via `jp_lock`.
  A client that finds `host.sock` absent or refusing connections acquires
  `host.lock`, re-checks `host.sock`, spawns a detached `jp host serve
  --idle-timeout <duration>` process that signals readiness over an inherited
  pipe once listening, releases `host.lock`, and connects.
- **Idle vs. persistent lifetime.** An on-demand Host exits automatically when
  attached clients, active turns, and leased MCP servers remain at zero for the
  configured idle timeout (default: 5 minutes).
  `jp host serve` started explicitly without `--idle-timeout` stays running
  until `jp host stop` or `SIGINT`/`SIGTERM`.
- **Build skew during development.** `connect` and `ready` exchange both the
  protocol version and the `jp` build digest.
  When a CLI invocation connects to an on-demand Host whose build digest differs
  (such as after compiling a new `./target/debug/jp` in a worktree):
  - If the Host has no active turns, the client sends `stop`, waits for exit,
    and starts a fresh on-demand Host from its own binary.
  - If the Host has active turns and the protocol version is compatible, read
    and `attach` commands proceed with a `chrome` notice naming both builds,
    while a new `jp query` warns and runs in-process (`--no-daemon`) unless the
    Host was started persistently (`jp host serve`), in which case the
    persistent Host runs the turn.

### Client-to-Host protocol

The protocol is newline-delimited JSON (NDJSON) over any bidirectional byte
stream (`AsyncRead + AsyncWrite`).
Unlike [RFD 072], where the Host spawns a child and sends `init`, the client
initiates the connection:

| Direction | Message      | Purpose                                                   |
| --------- | ------------ | --------------------------------------------------------- |
| -> Host   | `connect`    | Protocol version, build digest, client name,              |
|           |              | `can_prompt`, and optional durable client `session_id`.   |
| <- Host   | `ready`      | Negotiated protocol version, Host build digest, and       |
|           |              | persistent vs. on-demand mode.                            |
| <- Host   | `exit`       | Connection refused (incompatible protocol version),       |
|           |              | with a user-facing `reason`.                              |
| -> Host   | `<request>`  | Correlated workspace, conversation, or turn request       |
|           |              | carrying `id: RequestId`.                                 |
| <- Host   | `<response>` | Correlated response echoing `id` (or `error` naming       |
|           |              | `id` and an error code).                                  |
| <- Host   | `turn_event` | Asynchronous push carrying `turn_id`, `conversation`,     |
|           |              | and a `TurnToFrontend` message ([RFD 152]).           |
| -> Host   | `to_turn`    | Client input to an attached turn carrying `turn_id` and   |
|           |              | a `FrontendToTurn` message ([RFD 152]), or `decline`. |

#### Workspace and conversation operations

Workspace-scoped requests carry `WorkspaceRef { id, root }` ([RFD 114]) and
reuse the data payloads of `jp_plugin::message`, adding the operations required
by built-in CLI commands so no client accesses storage files directly:

- **Discovery and config:** `list_workspaces`, `read_config`, `list_configs`.
- **Conversation reads:** `list_conversations` (augmented with live turn state:
  `idle`, `running`, or `waiting_for_input { prompt_kind }`), `read_events`.
- **Conversation mutations:** `create_conversation`, `fork_conversation`,
  `archive_conversation`, `unarchive_conversation`, `remove_conversation`,
  `set_title`, `edit_labels`, `compact`, `summarize`, `set_config`,
  `edit_attachments`.
- **Drafts and sessions:** `read_draft`, `write_draft`, `get_session_target`,
  `set_session_target` (keyed by the connection's `session_id`, following [RFD
  020] and [RFD 087]).

Every conversation read and lock acquisition in the Host revalidates on-disk
state under the conversation lock so out-of-band edits or `--no-daemon` runs are
never overwritten by stale cached state.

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

    /// Existing conversation ID, or `NewConversation` parameters (optional
    /// title, local-only projection flag, expiration duration).
    pub target: TurnTarget,

    /// Optional `last_root` precondition checked under the conversation lock
    /// before updating `metadata.local.json` (RFD 114).
    pub expected_last_root: Option<LastRoot>,

    /// Opening user message text.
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
    /// `--non-interactive`, RFD 049).
    pub interactive: bool,

    /// Whether to subscribe the calling connection to this turn immediately
    /// (`false` under `--detach`).
    pub attach: bool,
}

pub enum ConfigDirective {
    /// A `key=value` or `key:=json` assignment applied via `AssignKeyValue`.
    Assign(KvAssignment),

    /// A named config resolved by the Host against the target checkout's
    /// `config_load_paths` (user-global, workspace, user-workspace).
    Named(String),

    /// A pre-loaded partial config (with relative `extends` already resolved by
    /// the client) from a file path on the client's filesystem.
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
        /// Canonical label recorded on the request resource metadata.
        declaration: String,
        /// Snapshot payload read by the client.
        resource: Resource,
    },
}
```

When `StartTurnRequest` creates a conversation without an explicit title, the
Host schedules background title generation and turn summaries through its
`TaskHandler`, matching `jp query`.

### Multi-client Turn Broker

Each running turn in the Host is managed by a `TurnBroker` wrapping the turn
loop's `TurnToFrontend` and `FrontendToTurn` channels ([RFD 152]).
Zero, one, or many client connections may be attached to a `TurnBroker` at any
moment.

```text
                       +--> Client 1 (terminal CLI, can_prompt = true)
┌───────────┐          |
│ turn loop │ <======> | TurnBroker (replay buffer + prompt table)
└───────────┘          |
                       +--> Client 2 (jp-serve-web, can_prompt = true)
```

1. **Replay buffer on `attach_turn`.** The Broker retains all `Delta` messages
   emitted since the last `Appended` or `Discarded` event, the current set of
   in-flight `Activity` states, and all open `Prompt`s (`PromptId -> Prompt`).
   Because every `Appended` event is persisted before `Delta` buffering resets,
   an attaching client first loads persisted history via `read_events`, then
   receives a `TurnSnapshot` containing the buffered deltas, active activities,
   and open prompts, followed by live `turn_event` messages in order.
2. **Prompt arbitration across clients.** When the turn loop emits `Prompt { id,
   prompt }`, the Broker records it as open and forwards it to every attached
   client with `can_prompt == true`.
   - The first valid `FrontendToTurn::Answer { id, answer }` received from any
     attached client resolves the prompt, forwards the answer to the turn loop,
     and broadcasts `TurnToFrontend::PromptClosed { id }` to all attached
     clients so sibling frontends dismiss their prompt UI.
   - Late or duplicate answers for a closed `PromptId` are ignored with a
     correlated notice.
   - A client that cannot render a specific prompt kind sends `DeclinePrompt {
     id }`, which marks only that client as declined for `id`.
     If every attached `can_prompt` client declines `id`, the Broker synthesizes
     a declined answer so the turn loop applies its [RFD 049] detached prompt
     policy.
3. **Detached prompt holding.** When an interactive turn (`interactive: true`)
   emits or holds an open `Prompt` while zero `can_prompt` clients are attached
   (because the user started with `--detach`, pressed `Ctrl+Z`, or lost their
   connection), the Broker holds the prompt open and reports the conversation as
   `waiting_for_input` in `list_conversations`.
   As soon as a `can_prompt` client attaches, `TurnSnapshot` delivers the held
   prompt and the turn resumes once answered.
   When `interactive` is `false` (`--non-interactive`), the turn loop emits no
   prompts and applies [RFD 049] `detached` policies immediately.
4. **Secret prompts.** Prompts marked secret ([RFD 152]) are delivered only to
   clients that advertise secret-input support (`TerminalPromptBackend` no-echo
   input or secure UI fields), never logged, and redacted in stored inquiry
   events ([RFD 082]).

### Pipelines and signals

- **Piped stdin and stdout.** In `echo foo | jp query "fix" | head`, the CLI
  client reads piped `stdin` before connecting and sends `TurnToFrontend`
  content to its local `Printer` formatted for its own stdout mode (TTY ANSI,
  piped plain text, or `--format json`).
- **Prompts in pipelines.** `can_prompt` is true when `/dev/tty` is available
  and `--non-interactive` is not set ([RFD 049]), so `jp query | less` still
  prompts on `/dev/tty`.
- **`Ctrl+C`, `Ctrl+Z`, and `SIGPIPE`.** `Ctrl+C` in the terminal client sends
  `FrontendToTurn::Interrupt`, receives the interrupt prompt from the turn loop
  ([RFD 152]), and escalates per [RFD 092].
  `Ctrl+Z` sends `detach_turn` and exits cleanly.
  On `SIGPIPE` from a closed downstream pipe, the client sends
  `FrontendToTurn::Act { action: Stop }` before exiting so pipelines terminate
  cleanly by default; passing `--persist-on-sigpipe` detaches instead.

### Convergence with command-plugin frontends

Multi-workspace frontend plugins (`jp-serve-web`, `jp-serve-chat`) connect to
`host.sock` (auto-starting an on-demand Host if none is running) rather than
holding an isolated `Workspace` cache inside a parent `jp` process.
`jp-serve-web` subscribes to `turn_event` streams for open browser tabs (via SSE
or WebSocket) and forwards `Prompt` and `Answer` messages for tool approvals and
inquiries, replacing 1-second `read_events` polling.
Single-workspace command plugins (`jp ticket`, `jp rfd`, `jp wiki`, `jp review`)
keep their existing [RFD 072] child-process stdio dispatch.

## Drawbacks

### Background daemon lifecycle

Running every `jp query` through `host.sock` adds a background daemon process on
single-user laptops.
Although idle timeout reclaims it automatically, crashes, hung providers, or
version mismatches during `jp` development introduce daemon management state
that pure in-process execution lacked.

### Serialization on every foreground query

Every query serializes requests and `TurnToFrontend` deltas over a local socket.
Local IPC throughput far exceeds LLM token streaming rates, so user-visible
latency is unaffected, at the cost of encoding and decoding overhead.

### Long-held conversation locks on unanswered detached prompts

Holding a prompt open while zero clients are attached keeps the conversation's
`ConversationLock` held until a client answers or runs `jp conversation kill`.
`jp conversation ls` and `jp host status` surface `waiting-for-input` turns
explicitly so held locks are never silent.

## Alternatives

### One server process per query ([RFD 027])

[RFD 027] spawns a dedicated `jp _serve` daemon per query that exits when the
turn finishes.
A per-query daemon cannot list workspaces, start new conversations for a browser
or mobile client, or share warm MCP server leases across turns ([RFD 113]).
Accepting this RFD replaces and abandons [RFD 027].

### Run foreground `jp query` in-process unless `host.sock` is already up

`jp query` could run in-process by default and use `host.sock` only when
`--detach` is passed or `jp host serve` was started beforehand.
Rejected because a user cannot press `Ctrl+Z` to detach from a long turn or open
`jp serve web` to inspect an already-running terminal query unless they
remembered to start the daemon before starting the query.
`--no-daemon` preserves the in-process path where needed.

### An external `jp-serve-api` command plugin owning client multiplexing

`jp` could stay a single-pipe parent process ([RFD 072]) and delegate socket
listening and multi-client brokering to an official command plugin.
Rejected because local `--detach`, `Ctrl+Z`, and `jp conversation attach` are
core CLI workflows that must work without installing an external server plugin,
and funneling multiple clients through one newline-JSON child pipe forces the
plugin to duplicate turn replay buffering and prompt arbitration.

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
  resolution and matching checkouts across filesystems) is specified in a
  companion RFD building on `jp host connect`.
- **Execution sandboxing in VMs or containers.** The Host executes tools in the
  addressed checkout's configured execution environment; isolating tool and MCP
  processes inside a VM or container is orthogonal work below `HostService`.

## Risks and Open Questions

### Orphaned turns waiting indefinitely on detached prompts

A user who detaches from a turn that later hits a tool approval prompt leaves a
running turn and leased MCP servers open in the Host.
`jp host status` and `jp conversation ls` expose these turns, and an optional
per-workspace maximum prompt-hold timeout can auto-apply the [RFD 049] detached
policy if unanswered for hours.

### Concurrent `Answer` and `Interrupt` races across clients

Client A can send `Answer` for a tool prompt at the same instant Client B sends
`Act { action: Stop }`.
Because `TurnBroker` serializes inbound messages onto the single
`FrontendToTurn` channel of the turn loop, whichever arrives first governs, and
the turn loop's `PromptClosed` / `InterruptTaken` events keep all clients
consistent.

### Windows named-pipe security descriptors

Unix `0700` directory permissions enforce same-user access portably through
`std::os::unix::fs::PermissionsExt`, whereas Windows named pipes default to
broader read access unless created with an explicit DACL restricting access to
the owner SID.
The Windows IPC listener must set an explicit owner-only security descriptor and
test cross-user rejection.

## Implementation Plan

### Phase 1: `HostService` in-process and `--no-daemon`

Implement `HostService` and `TurnBroker` over `AsyncRead + AsyncWrite` streams
using [RFD 113], [RFD 114], and [RFD 152], and wire `jp query --no-daemon`
through an in-memory stream pair.
Existing CLI behavior and tests pass unchanged.
Depends on [RFD 113], [RFD 114], and [RFD 152].
Mergeable independently.

### Phase 2: `jp host` daemon, `host.sock`, and `jp host connect`

Add the platform IPC listener (`host.sock` / named pipe), `host.lock` race-free
auto-start, idle timeout, build-digest handshake handling, and the `jp host
serve`, `connect`, `status`, and `stop` subcommands.
Switch foreground `jp query` to connect through `host.sock` by default.
Depends on Phase 1.
Mergeable independently.

### Phase 3: Detach, attach, kill, and multi-client replay

Add `--detach`, `Ctrl+Z` detach, `jp conversation attach` (with `TurnSnapshot`
replay and `--tail`), `jp conversation kill`, and live `running` /
`waiting-for-input` status in `jp conversation ls`.
Retire [RFD 027] as Abandoned upon acceptance.
Depends on Phase 2.
Mergeable independently.

### Phase 4: `jp-serve-web` and `jp-serve-chat` on `host.sock`

Migrate `jp-serve-web` and `jp-serve-chat` to connect to `host.sock` and consume
`turn_event` streams and interactive `Prompt`/`Answer` messages (resolving
`T-1hva7by` and `T-1hetcnt`).
Depends on Phases 2 and 3.
Mergeable independently.

## References

- [RFD 020]: Parallel Conversations; per-session active conversation mappings
  and conversation locks.
- [RFD 027]: Client-Server Query Architecture; the single-query IPC server
  design superseded in scope and retired by this RFD.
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
- [RFD 141]: Conversations Resolve from Their Stored Config.
- [RFD 152]: Frontend-Neutral Turn Loop (`TurnToFrontend` and `FrontendToTurn`).
- `T-1hva7by` and `T-1hetcnt`: Interactive prompt forwarding for delegated
  plugin turns.
- `crates/jp_cli/src/cmd/plugin/dispatch.rs` and
  `crates/jp_plugin/src/message.rs`: Current host message loop and wire
  payloads.

[RFD 020]: 020-parallel-conversations.md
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
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
