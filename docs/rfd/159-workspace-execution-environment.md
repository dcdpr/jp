# RFD 159: Workspace Execution Environment

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 113]
- **Required by**: [RFD 160]
- **Summary**: Isolates workspace processes, stdio MCP servers, and project-file
  operations behind an Environment trait and a schema-free jp-worker binary.

## Summary

Every workspace process and project-file operation (during turns as well as
workspace-touching commands such as `jp attachment` and label hooks on `jp
conversation fork`) runs through an `Environment` boundary (`jp_environment`)
that separates JP's trusted control plane from the checkout where tools,
third-party `stdio` MCP servers, and workspace attachments execute.
`LocalEnvironment` implements that boundary directly in-process for local
checkouts, while `jp-worker` serves the same interface over a multiplexed byte
stream inside an isolated VM, container, OS jail, or remote machine.
Configuration, durable conversation storage, `credentials.json`, `host.sock`,
LLM provider requests (including `claude-agent-acp`), and tool approval policy
remain on the Host and never enter `jp-worker`.

## Motivation

`jp query` executes untrusted code with the full OS privileges and filesystem
reach of the process holding the user's secrets and durable conversations:

- **Tools and MCP servers share the user's home directory and secrets.** Local
  tools, third-party `stdio` MCP servers, `cmd:` attachments, and label commands
  spawn directly on the Host machine, where they can read `credentials.json`,
  `~/.claude`, `~/.ssh`, and user-local conversation history across every
  workspace (`$XDG_DATA_HOME/jp/`).
- **Running all of `jp` inside a VM or container moves state into the sandbox.**
  Putting the full `jp` process inside a VM exposes provider API keys, OAuth
  refresh tokens, and `claude-agent-acp` subscription logins to prompt-injected
  tools and prevents air-gapped (`--network=none`) tool containers.
  It also loses durable conversations ([RFD 031]) when a disposable container
  exits unless user-local storage is bind-mounted back into the untrusted guest.
- **Moving the turn loop alone into the VM splits the control plane.** Keeping
  storage on the Host while moving `TurnCoordinator` and `Provider` into the VM
  either leaves credentials in the VM or forces LLM responses to stream from the
  Host into the VM and back out for rendering.
  That split also breaks `claude-agent-acp` ([RFD 110]), conflicts with
  tool-initiated config deltas ([RFD 078], [RFD 145]), and leaves Host-resolved
  `file:` attachments out of sync with guest tool reads.

What actually needs the sandbox is narrower: running workspace subprocesses,
hosting third-party `stdio` MCP servers, and reading or writing project files.

## Design

### User-facing behavior

For a local workspace, `jp` constructs a `LocalEnvironment` rooted at the
selected checkout and runs tools, MCP servers, and attachments directly
in-process on the Host machine, with no extra process or serialization step.

When a workspace or conversation connects to an external `jp-worker` process
(started as `jp-worker --root /work/project` over any byte-stream runner):

- Local tool commands, custom argument formatters, third-party `stdio` MCP
  servers, `cmd:` attachments, and `file:` attachments all execute against
  `/work/project` on the worker machine.
  Passing `--attach src/main.rs` and later calling `fs_grep_files` read the same
  checkout tree.
- LLM requests, `credentials.json`, `claude-agent-acp` ([RFD 110]), `RunMode`
  and `ResultMode` prompts ([RFD 152]), config resolution, and durable
  conversation writes stay on the Host.
  The worker machine requires no LLM credentials and no outbound network route
  to model providers.
- Because `jp-worker` knows no `AppConfig` or `ConversationStream` types,
  updating `jp` or testing a modified config schema in a local worktree does not
  require rebuilding `jp-worker` inside the VM or container.

### Host versus Execution Environment split

| Concern                                                                        | Owner                 |
| ------------------------------------------------------------------------------ | --------------------- |
| Config resolution (`.jp/config.toml`) and conversation config pinning          | Host                  |
| Durable conversation storage, workspace projections, and locks ([RFD 031]) | Host                  |
| `credentials.json`, OAuth refresh, and `claude-agent-acp`                      | Host                  |
| `TurnCoordinator`, `ToolCoordinator`, and the MCP Host ([RFD 109])         | Host                  |
| `jp_mcp::server::Service` argument validation and release gates                | Host                  |
| One-shot subprocesses (tools, formatters, `cmd:`, labels)                      | Execution Environment |
| Long-lived `stdio` child processes (third-party MCP servers)                   | Execution Environment |
| Workspace project-file reads, writes, walks, and binary digests                | Execution Environment |

On the Anthropic subscription route ([RFD 110]), `claude-agent-acp` runs on the
Host with Claude Code's built-in file and shell tools disabled and submits every
tool call over loopback HTTP to `jp_mcp::server::Service` on the Host, which
dispatches execution through `Environment`.

### The `Environment` contract

`jp_environment` defines the `Environment` trait and its supporting data types:

```rust
/// Identity and platform facts reported by an execution environment.
pub struct EnvironmentInfo {
    /// Workspace ID read from `.jp/.id` under `root`. The Host verifies it
    /// against the target workspace before any operation runs.
    pub workspace_id: String,

    /// Canonical checkout root inside the environment, passed to tools as
    /// `context.root` and used as the default working directory.
    pub root: Utf8PathBuf,

    /// Operating system and CPU architecture of the environment, used for
    /// per-platform checksums, plugin lookup, and tool platform filtering.
    pub platform: TargetPlatform,
}

/// An isolated or local checkout context for processes and project files.
pub trait Environment: Send + Sync {
    /// Stable identifier of this environment instance for MCP pool keying.
    fn id(&self) -> EnvironmentId;

    /// Verified workspace ID, canonical root, and target platform.
    fn info(&self) -> &EnvironmentInfo;

    /// Process runner for one-shot commands (`local` tools, formatters,
    /// `cmd:` attachments, label commands, and one-shot plugin tools).
    fn process_runner(&self) -> Arc<dyn ProcessRunner>;

    /// Spawn a long-lived interactive child process (`stdio` MCP servers and
    /// RFD 009 stateful tools) in its own process group.
    fn spawn_stdio(&self, spec: StdioSpec) -> BoxFuture<'_, Result<StdioChild, EnvironmentError>>;

    /// Scoped project-file and binary-inspection operations under `info().root`.
    fn fs(&self) -> &dyn EnvironmentFs;
}
```

#### 1. One-shot processes (`process_runner`)

`Environment::process_runner` returns a `jp_process::ProcessRunner`:

- Relative `ProcessSpec::dir` paths resolve against `info().root`.
- `Watch::stderr_lines` streams lines as they arrive so tool progress activities
  ([RFD 152]) update live.
- Cancelling `Watch::cancellation` interrupts the child process group inside the
  environment and escalates to `SIGKILL` (or Windows job termination) after
  `Watch::grace`, so timed-out or cancelled tools never leave orphan processes
  behind in a persistent VM.

#### 2. Interactive stdio processes (`spawn_stdio`)

`StdioChild` exposes `stdin: Pin<Box<dyn AsyncWrite + Send>>`, `stdout:
Pin<Box<dyn AsyncRead + Send>>`, a bounded `stderr` line receiver, and an
explicit `kill` / drop-cleanup handle.

`jp_mcp::Client` starts third-party `stdio` MCP servers through `spawn_stdio`
and passes `(stdout, stdin)` directly to `rmcp` as the client transport:

- Every `stdio` MCP server configured under `providers.mcp` runs inside the
  `Environment`, confined to its filesystem and network.
- Dropping the MCP connection closes `stdin` and terminates the server process
  group inside the environment.
- In the process-wide MCP pool ([RFD 113]), `stdio` server leases key on
  `(environment.id(), server_id, server_config, spawn_dir)` so two environments
  or two spawn directories never share an MCP server lease, while consecutive
  turns sharing a warm `Environment` and spawn directory reuse running MCP
  servers without cold-starting them.

#### 3. Scoped workspace filesystem (`EnvironmentFs`)

`EnvironmentFs` confines all project-file paths to `info().root` (rejecting `..`
escapes and unapproved symlinks outside `root`):

| Operation     | Purpose                                                              |
| ------------- | -------------------------------------------------------------------- |
| `stat`        | Return existence, entry kind (`file`, `dir`, `symlink`), size,       |
|               | canonical workspace-relative target, and optional SHA-256 digest.    |
| `resolve_bin` | Locate an executable on the environment `$PATH` or plugin install    |
|               | directory and return its canonical path and SHA-256 digest.          |
| `read`        | Read file bytes up to a caller-supplied size limit.                  |
| `write`       | Atomically write or create a file under `root`.                      |
| `remove`      | Delete a file under `root`.                                          |
| `rename`      | Rename a path within `root`.                                         |
| `walk`        | Match include and exclude globs using `ignore::WalkBuilder` rules on |
|               | the environment filesystem and return matched entries (with optional |
|               | file bytes up to a batch budget) in one round trip.                  |

Running `walk` inside the environment avoids hundreds of directory-listing round
trips when resolving glob `file:` attachments such as `crates/**/*.rs` over SSH
or a container pipe.

### Caller migration onto `Environment`

#### `jp_mcp::server`

`jp_mcp::server` holds an `Arc<dyn Environment>`.
`tool_context` populates `context.root` from `environment.info().root`, and
built-in workspace-file tools ([RFD 145], [RFD 146]) read files through
`environment.fs()`.

#### `jp_mcp::Client`

`jp_mcp::Client` verifies `providers.mcp.<server>.checksum` via
`environment.fs().resolve_bin` and spawns `stdio` servers via
`environment.spawn_stdio`.
HTTP MCP servers (`type = "http"`) connect from the Host so HTTP authentication
headers stay outside `jp-worker` and air-gapped workers remain supported,
operating under the same Host configuration trust boundary as `providers.llm.*`
endpoints (see [Non-Goals](#non-goals)).
Routing HTTP MCP connections through the worker is left to a future setting.

#### Attachments and labels

An `Environment` belongs to a checkout rather than solely to a turn.
`jp_attachment_file_content` reads and globs files through `environment.fs()`,
`jp_attachment_cmd_output` runs commands through `environment.process_runner()`,
and `jp_cli::cmd::label::resolve` runs label commands (including `Trigger::Fork`
rules during `jp conversation fork`) through `environment.process_runner()`.
CLI path parsing for `--attach` and `jp attachment add` / `print` uses lexical
workspace-containment normalization (`AttachmentUrlOrPath::parse_unchecked`)
rather than checking `path.exists()` on the Host filesystem, deferring existence
and size checks to `EnvironmentFs` so files generated inside a VM can be
attached.
External non-workspace schemes (`http:`, `github:`, `bear:`, `jp:`) resolve on
the Host.

#### Access-policy compilation ([RFD 076])

`compile_fs` canonicalizes workspace-relative `access.fs` paths through
`environment.fs().stat` against `environment.info().root`.
`external = true` rules and `--mount` paths outside `root` apply only when the
target path resolves inside that environment, and external-path `ApprovalStore`
grants are keyed by environment identity so a path approved on `local` never
authorizes the same path spelling in another environment.
Unresolvable or unapproved external rules are dropped with a warning, preserving
`compile_policy`'s fail-closed deny-all sentinel whenever all declared `fs`
rules compile away.

### Environment variable isolation

Host shell variables frequently contain both development toolchain state
(`RUSTFLAGS`, `PKG_CONFIG_PATH`, `SDKROOT` from `direnv` or `nix develop`) and
provider secrets (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, cloud tokens).
Environment inheritance separates local execution, cross-machine isolation, and
per-tool sandboxing:

- **`LocalEnvironment` preserves parent-shell inheritance:** By default,
  `LocalEnvironment` inherits the Host process environment (`ProcessSpec {
  clean_env: false }`), matching [RFD 157]'s embedded default so per-directory
  development shells continue working unchanged.
  Mandatory per-subprocess environment stripping on `LocalEnvironment` remains
  governed by [RFD 075] (`access.env`).
- **Isolated `jp-worker` never inherits Host environment variables:** No ambient
  Host environment variable crosses the wire into `jp-worker`.
  Processes spawned by `jp-worker` resolve `PATH`, `HOME`, and variable names
  listed in `providers.mcp.<server>.variables`, `cmd:` `env` parameters, or [RFD
  076] `access.env` rules from the guest OS environment of `jp-worker` (filtered
  further when [RFD 075] sandboxing is active inside the guest).
- **Explicit non-secret overrides:** Literal key-value overrides configured
  directly in TOML (or tool template variables that read no Host environment
  secrets) pass explicitly in `ProcessSpec::env` and `StdioSpec::env`.

### Per-platform checksums and command-plugin tools

A macOS Host driving a Linux VM cannot verify Linux binaries against a single
macOS SHA-256 digest or execute a macOS `jp-ticket` binary path inside Linux.

#### Per-platform `checksum` configuration

`ChecksumConfig` (used by `providers.mcp.<server>.checksum` and
`plugins.command.<name>.checksum`, [RFD 077]) accepts either a single digest or
a map keyed by `<os>-<arch>` (such as `linux-aarch64`, `macos-aarch64`,
`windows-x86_64`):

```toml
[providers.mcp.grizzly.checksum]
algorithm = "sha256"
macos-aarch64 = "4a8b..."
linux-aarch64 = "9c1f..."
```

When a platform map is given, JP looks up `environment.info().platform` and
refuses to start the binary if the active platform has no entry or its digest
does not match.

#### Command-plugin tools (`source = "plugin.command.<plugin>"`)

Tool-serving command plugins (`jp-ticket`, `jp-rfd`, `jp-wiki`) execute as
one-shot subprocesses receiving `InitMessage` on `stdin` and emitting
`ToolOutcome` on `stdout` ([RFD 072]):

1. During turn preparation, the Host queries `environment.fs().resolve_bin` for
   each required `jp-<plugin>` binary in the environment.
2. The Host evaluates [RFD 077] admission (`deny`, `checksum`, `allow`, `ask`)
   against the binary digest for `environment.info().platform`, matching the
   platform-specific SHA-256 in `registry.json` for official plugins or
   prompting the user on the frontend under `ask`.
   Remembered records in `plugin-approvals.json` key on `(plugin_kind,
   plugin_name, environment_scope)` rather than `plugin_name` alone so approving
   a tool binary inside an isolated environment never grants Host-level
   command-plugin execution.
3. On each tool call, `jp_mcp::server::command` asks the environment to
   re-verify the admitted binary path and SHA-256 before spawning it with
   `init.workspace.root` set to `environment.info().root`.

For any non-`local` environment, `CommandPlugins::init_message` sets
`init.workspace.storage` to `<environment.root>/.jp` (never the Host storage
path), leaves `init.paths` (`user_data`, `user_config`, `user_workspace`) empty,
and populates `init.config` with only the invoked plugin's own options by
default (including sibling plugin option subtrees, such as `ticket` and `wiki`
directory settings for `jp-rfd`, only when explicitly permitted, so unrelated
plugin options and Host configuration never enter the sandbox).
Plugins that read and write only under `workspace.root` (`jp-ticket`, `jp-rfd`,
`jp-wiki`) run without modification.
A plugin tool that requires `user_workspace` fails fast with an explicit
diagnostic unless configured with a workspace-relative directory.

### `LocalEnvironment`, `jp-worker`, and the wire protocol

#### `LocalEnvironment`

`LocalEnvironment` wraps `SystemProcessRunner`, `tokio::process::Command`, and
local filesystem operations directly in Rust with no framing or copying.

#### `jp-worker`

`jp-worker` is a standalone binary (`jp-worker --root <path>`) serving one
checkout over `stdin` and `stdout`.
`jp_environment` depends only on `jp_process` and `jp_tool` (plus transport
framing and TLS crates), and neither `jp_environment` nor `jp-worker` may depend
on `jp_config`, `jp_conversation`, `jp_llm`, `jp_mcp`, `jp_workspace`,
`jp_storage`, or any terminal crate.

#### Multiplexed framing

Because parallel tool calls, live `stderr` streaming, `EnvironmentFs` reads, and
multiple long-lived `stdio` MCP servers share one connection concurrently, the
`jp-worker` protocol uses length-prefixed multiplexed frames over the byte
stream:

- **Control channel (`stream 0`).** Carries the versioned `init` -> `ready` /
  `exit` handshake (reporting `ProtocolVersion` and `EnvironmentInfo`),
  correlated request/response messages (`exec`, `spawn_stdio`, `cancel`, `stat`,
  `resolve_bin`, `read`, `write`, `remove`, `rename`, `walk`), and structured
  `log` records forwarded to Host `tracing`.
- **Data streams (`stream N`).** Carry raw `stdin`, `stdout`, and `stderr` byte
  chunks plus independent `eof` and `window_update` frames for active child
  processes and large file reads.
  Raw byte framing avoids base64 expansion and head-of-line blocking.
- **Connection drop and uncertain outcomes.** If the stream closes, `jp-worker`
  terminates every active one-shot and `stdio` process group it spawned and
  exits.
  On the Host side, any operation that had not yet been sent is not executed,
  while any mutating operation (`exec`, `spawn_stdio` tool call, `write`,
  `remove`, `rename`) whose request frame was already sent before the disconnect
  is recorded with an uncertain outcome (stating that the side effect may have
  executed before the connection dropped).
  The Host stops releasing further calls, never retries an uncertain operation
  automatically, preserves already-completed results, and fails the turn.

### Trust and mount boundaries

#### Workspace identity check

`jp-worker` reads `<root>/.jp/.id` on startup and exits with an error if
`.jp/.id` is missing.
The Host refuses to use an `Environment` whose `workspace_id` differs from the
workspace ID of the conversation.

#### Host-owned configuration and trust boundaries

The Host never loads `.jp/config.toml`, `.jp.toml`, or `.jp/conversations/`
through `EnvironmentFs`.
It reads and writes those files directly in the Host checkout directory, and
isolated environments must never receive access to `host.sock`,
`credentials.json`, or forwarded SSH/authentication agents on the Host.

In general, the Host cannot trust executable or configuration inputs that an
isolated environment can modify:

- Mounting `.jp/` and `.git/hooks` read-only on a shared bind-mount reduces
  accidental damage, but does not prevent a guest process from writing nested
  `.jp.toml` files, files referenced through relative `extends`, Host scripts in
  the shared tree, or projected conversation files later imported from a synced
  directory.
- Adversarial isolation against prompt-injected tools requires an unshared
  working tree inside the VM or container, with changes brought back as reviewed
  code diffs and without automatic import of untrusted configuration.

#### Composition with OS sandboxes ([RFD 075])

Per-call OS confinement (`sandbox-exec`, Landlock, Windows job objects) wraps
child spawns inside `LocalEnvironment` and `jp-worker` alike, so per-tool
`AccessPolicy` limits still apply inside a shared VM or container.

## Drawbacks

### MCP and attachment traffic crosses the stream

Running third-party `stdio` MCP servers and `file:` attachments inside
`jp-worker` routes MCP JSON-RPC calls and attached file bytes over the worker
stream.
Local pipes, VM virtio channels, and loopback SSH tunnels add negligible
latency, whereas a high-latency remote worker pays a round trip per MCP call.

### Two binary sets across heterogeneous platforms

When the Host is macOS and the environment is a Linux VM, toolchains, MCP
servers, and tool-serving command plugins (`jp-ticket`, `jp-rfd`, `jp-wiki`)
must be installed for Linux inside the VM alongside `jp-worker`.

### Host availability during an active turn

Because `TurnCoordinator` and LLM provider connections live on the Host, a
worker cannot advance a multi-cycle turn if the Host machine itself shuts down
mid-turn.
Running `jp host serve` on an always-on machine ([RFD 157]) keeps the Host
online independently of the user's laptop.

## Alternatives

### Run the turn loop and LLM providers inside the sandbox (`jp-agent`)

Move `TurnCoordinator`, `Provider`, `ToolCoordinator`, and `jp_mcp::server` into
an agent binary inside the VM while keeping conversation storage on the Host.
Rejected because it either exposes `credentials.json` and `claude-agent-acp`
logins inside the sandbox, or requires reverse-proxying LLM streams from the
Host into the VM and back out (which still fails for `claude-agent-acp`).
It also forces Host write-filtering rules that break tool config deltas ([RFD
078], [RFD 145]) and couples the guest binary to `AppConfig` schema changes.

### Run all of `jp` inside the sandbox under an outer router

Run a complete headless `jp` workspace host inside each VM or container.
Rejected as the isolation model because durable conversation storage ([RFD 031])
and provider credentials live inside the untrusted or ephemeral guest, or
require cross-VM storage mounts with fragile `flock` semantics and outbound
internet access from the sandbox to LLM APIs.

### Intercept only `jp_process::ProcessRunner`

Wrap `ProcessRunner` alone in an SSH or container prefix command without
`spawn_stdio` or `EnvironmentFs`.
Rejected because third-party `stdio` MCP servers (`jp_mcp::Client`) bypass
`ProcessRunner` and would continue running unvetted on the Host machine, and
`file:` attachments would read the Host checkout instead of the guest working
tree.

### Expose the sandbox as an upstream HTTP MCP server

Run an MCP server inside the VM that provides built-in `bash` and `fs_*` tools.
Rejected because it replaces JP's declarative `.jp/mcp/tools/` definitions,
command-plugin tools, and configured third-party `stdio` MCP servers instead of
running them unmodified inside the sandbox.

## Non-Goals

- **Runner plugin discovery, transport configuration, and VM provisioning.** How
  JP starts or connects to a `jp-worker` stream (`local` vs. runner plugins such
  as SSH, Vagrant, or Docker) and how long environment leases are cached across
  operations belong in a separate RFD for workspace runners.
- **Cryptographic authentication and encryption of the worker stream.** Securing
  the byte stream with post-quantum TLS 1.3 and key fingerprints belongs in a
  separate RFD for secure runner connections.
- **Host-less workspaces.** The Host requires a checkout directory containing
  `.jp/` on its own disk for config resolution and workspace projections.
- **Restricting which Host-side settings a repository or projected conversation
  may set.** Stored conversation configurations ([RFD 141]) do not retain
  per-field file-layer provenance, and repository `.jp/config.toml` or projected
  conversations can configure Host-evaluated settings such as
  `providers.llm.*.base_url`, HTTP `providers.mcp` endpoints and
  `bearer_token_env`, `plugins.command.*.run`, and `editor.cmd`.
  Constraining untrusted workspace and projected configuration is separate,
  cross-cutting configuration-trust work.
- **Interactive PTY tools ([RFD 010]).** `spawn_stdio` covers pipe-based `stdio`
  processes.
  Terminal PTY allocation across `jp-worker` can extend the stream protocol once
  [RFD 010] lands.

## Risks and Open Questions

### Plugin tools that depend on `user_workspace` (`jp-review`)

`jp-review` stores review passes and blobs under `init.paths.user_workspace` by
default, which `jp review delegate` polls on the Host.
In a non-`local` environment where `init.paths` is empty, `review_*` tools need
either a workspace-relative review store path or Host-side execution reading
tracked files via `EnvironmentFs`.

### `claude-agent-acp` environment snapshot path

On the Anthropic subscription route ([RFD 110]), `claude-agent-acp` records the
Host checkout path as `workingDirectory` in its native session context, while
tool calls run against `environment.info().root` inside `jp-worker`.
Because JP's file tools use workspace-relative paths, relative tool calls behave
identically, though absolute paths guessed by the model from `workingDirectory`
would differ when Host and worker paths differ (`T-250vbk9`).

### Backpressure across multiplexed `stdio` streams

A noisy tool writing megabytes of `stderr` must not starve an in-flight MCP
`stdio` response on the same worker stream.
Per-stream credit windows on data frames (or bounded `stderr` dropping matching
the activity-output rule in [RFD 152]) must be verified under concurrent load in
Phase 2.

## Implementation Plan

Each phase can merge independently.

### Phase 1: `jp_environment` and `LocalEnvironment`

Create `jp_environment` with `Environment`, `EnvironmentInfo`, `EnvironmentFs`,
`StdioSpec`, `StdioChild`, and `LocalEnvironment`.
Add per-platform `ChecksumConfig` map support in `jp_config`.
Depends on nothing, and introduces no behavior change.

### Phase 2: `jp-worker` binary and multiplexed stream client

Implement the multiplexed wire protocol (`WorkerServer` and
`RemoteEnvironment`), environment-variable isolation, process-group cleanup on
disconnect, and the `jp-worker` binary.
Run shared compliance tests exercising `LocalEnvironment` and
`RemoteEnvironment` (connected over an in-memory duplex stream) across one-shot
commands, cancellation, `spawn_stdio`, and `walk`.
Depends on Phase 1.

### Phase 3: Migrate `jp_mcp`, attachments, labels, and access compilation

Thread `Arc<dyn Environment>` through `jp_mcp::server` (with per-plugin narrowed
`InitMessage` payloads for non-`local` plugin tools), `jp_mcp::Client` (keying
[RFD 113] `stdio` server leases by `(EnvironmentId, server_id, config,
spawn_dir)`), `jp_attachment_file_content`, `jp_attachment_cmd_output`, lexical
CLI attachment path parsing in `parser.rs`, `jp_cli::cmd::label::resolve`
(including `fork`), environment-scoped `compile_fs` and `plugin-approvals.json`
records, and cross-platform command-plugin tool admission.
Wire `jp_cli` to construct `LocalEnvironment` for checkout workspace operations,
run the existing query integration suite with both `LocalEnvironment` and an
in-process `RemoteEnvironment` fixture, and add the `Execution Environment`
glossary entry to `W-00dxybd`.
Depends on Phases 1 and 2, and on [RFD 113] Phase 1.

## References

- [RFD 009]: Stateful Tool Protocol; future consumer of `spawn_stdio`.
- [RFD 010]: PTY Infrastructure and Interactive Tool SDK.
- [RFD 031]: Durable Conversation Storage with Workspace Projection.
- [RFD 072]: Command Plugin System; one-shot `init` / `tool_outcome` tool
  execution.
- [RFD 075] and [RFD 076]: Tool Sandbox and Access Policy (`AccessPolicy` and
  per-process OS sandboxing).
- [RFD 077]: Plugin Configuration and Trust Policy (`ChecksumConfig` and plugin
  admission).
- [RFD 078] and [RFD 145]: Tool-initiated config deltas and `add_attachment`.
- [RFD 087]: Session-Scoped Active Workspace (`child_cwd` and `.jp/.id`
  liveness).
- [RFD 109]: In-Process JP MCP Server (`jp_mcp::server::Service` and the MCP
  Host).
- [RFD 110]: Anthropic Subscription Queries via ACP (`claude-agent-acp`).
- [RFD 113]: Context Decomposition and per-turn MCP server pool leases.
- [RFD 141]: Conversations Resolve from Their Stored Config.
- [RFD 146]: Access Grants for Built-in Tools.
- [RFD 152]: Frontend-Neutral Turn Loop.
- [RFD 157]: Multi-Client Host Daemon.
- `T-2908dw1`: Per-tool target platform filtering using
  `EnvironmentInfo.platform`.
- `crates/jp_process/src/lib.rs`, `crates/jp_mcp/src/server.rs`, and
  `crates/jp_mcp/src/client.rs`: Process and MCP spawn seams unified by
  `Environment`.
- `crates/jp_attachment_file_content/src/lib.rs`,
  `crates/jp_attachment_cmd_output/src/lib.rs`, and
  `crates/jp_cli/src/parser.rs`: Workspace attachment handlers and CLI path
  parsing routed through `Environment`.
- `crates/jp_mcp/src/server/command.rs` and
  `crates/jp_cli/src/access/compile.rs`: Command-plugin `InitMessage`
  construction and fail-closed access compilation.
- `crates/plugins/command/review/src/tool.rs`: Review tool handlers that read
  `init.paths.user_workspace`.
- `crates/jp_llm/src/provider/anthropic/acp/context.rs`: Native
  `claude-agent-acp` session context (`workingDirectory`).

[RFD 009]: 009-stateful-tool-protocol.md
[RFD 010]: 010-pty-infrastructure-and-interactive-tool-sdk.md
[RFD 031]: 031-durable-conversation-storage-with-workspace-projection.md
[RFD 072]: 072-command-plugin-system.md
[RFD 075]: 075-tool-sandbox-and-access-policy.md
[RFD 076]: 076-tool-access-grants.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 087]: 087-session-scoped-active-workspace.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 110]: 110-anthropic-subscription-queries-via-acp.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 145]: 145-built-in-add_attachment-tool.md
[RFD 146]: 146-access-grants-for-built-in-tools.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
[RFD 157]: 157-multi-client-host-daemon.md
[RFD 160]: 160-workspace-runners.md

