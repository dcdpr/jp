# RFD 158: Remote Host Targeting and Thin CLI Client

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 157]
- **Summary**: Routes built-in CLI commands to a remote Host daemon over stdio,
  matching checkouts across machines without local workspace storage.

## Summary

`jp` targets a `jp host` daemon on another machine over a configured byte-stream
transport command (such as `ssh -T <host> jp host connect`) and runs built-in
commands (`query`, `conversation`, `workspace`, `config`, `attachment`, and
`host`) as a thin client.
When targeting a remote Host, the client bypasses local workspace configuration
and local conversation storage, matches a local checkout directory to its remote
counterpart by workspace ID and a configurable matching policy, and runs
rendering, interactive prompts, and `$EDITOR` locally.

## Motivation

An always-on machine running `jp host serve` ([RFD 157]), such as a home server
or Mac Mini, keeps turns running while a developer's laptop is asleep and gives
`jp serve web` and mobile clients a single durable conversation store and
credential set.

Without remote targeting in the `jp` CLI, driving that always-on Host from a
laptop creates three problems:

- **Every terminal workflow requires an interactive `ssh` session.** `$EDITOR`
  opens on the remote machine instead of locally on the laptop, and OSC 8 links
  or clipboard integrations have to cross SSH.
- **Local checkouts split state.** A developer who keeps synced checkouts on
  their laptop for local editing and runs `jp query` in that directory starts a
  separate conversation in local storage on the laptop using local credentials,
  rather than running on the always-on Host.
- **Piped input and drafts are awkward across SSH.** Piping local command output
  into `ssh host jp query` or round-tripping saved query drafts into a local
  editor requires manual plumbing.

## Design

### User-facing behavior

Named remote hosts and workspace routing rules live in user-global configuration
on the client machine (`~/.config/jp/config.toml`):

```toml
[hosts.springfield]
command = ["ssh", "-T", "springfield", "jp", "host", "connect"]
# Default: ["remembered", "sole", "ask"]

[hosts.routing]
workspaces = { "otvo8" = "springfield" }
```

When the developer runs `jp` inside a laptop checkout whose `.jp/.id` is
`otvo8`, `jp` connects to `springfield` automatically:

```sh
$ cd ~/Projects/jp.git/my-feature
$ jp query -c personas/architect "Review the retry state machine"
remote: springfield:/srv/work/jp.git/my-feature
# Streams output locally, prompts for tool approvals locally, and opens local
# $EDITOR when composing or editing arguments.
```

Pressing `Ctrl+Z` (or closing the laptop lid) detaches the laptop CLI while
`springfield` continues executing the turn and servicing MCP servers.
Running `jp conversation attach` later reconnects to the live turn.

`--host` (or `JP_HOST`) overrides routing for a single invocation:

| Invocation                        | Target Host                                           |
| --------------------------------- | ----------------------------------------------------- |
| `jp --host springfield c ls`      | Named remote Host `springfield`.                      |
| `jp --host local query "..."`     | Local machine (embedded `HostService`, or `host.sock` |
|                                   | under `--daemon` / `--detach`), ignoring              |
|                                   | `hosts.routing` (for testing local builds).           |
| `jp query "..."` (no flag or env) | `hosts.routing.workspaces[<id>]`, falling back to     |
|                                   | `hosts.routing.default`, or `local` when unset.       |

### Client bootstrap and local config bypass

Targeting a remote Host changes what `jp` loads during startup:

| Concern                         | `local` target                       | Remote `<name>` target                             |
| ------------------------------- | ------------------------------------ | -------------------------------------------------- |
| User-global config on client    | Loaded into `ConfigPipeline`         | Read only for `hosts.*`, `editor.*`, and `style.*` |
| Local `.jp/config.toml` / `env` | Loaded into `ConfigPipeline`         | **Not read**                                       |
| Local `.jp/.id`                 | Identifies local `Workspace`         | Read only to obtain `WorkspaceId` for routing      |
| Local `Workspace` storage       | Opened directly (or via `host.sock`) | **Not opened and not written**                     |
| Conversation `ConfigPipeline`   | Resolved by local Host               | Resolved solely by remote Host                     |

Skipping the local workspace `ConfigPipeline` keeps one source of truth for turn
configuration: the checkout and user-global files on the remote Host.
Passing `jp query -c dev` from the laptop sends `ConfigDirective::Named("dev")`
([RFD 157]).
If `dev` does not exist in `config_load_paths` on the remote Host, the remote
Host rejects it the same way as a local run, regardless of what files exist on
the laptop.

The `[hosts]` configuration section is client-routing metadata.
Like loader directives, it is excluded from stored conversation `AppConfig`
snapshots and `ConfigDelta` entries so machine-local SSH commands never enter
conversation history or workspace projections.

### Transport execution

To connect to `hosts.<name>`, the client spawns `hosts.<name>.command`
(`CommandConfig`):

1. The child process starts in its own process group with `stdin`, `stdout`, and
   `stderr` piped.
   `Ctrl+C` at the client terminal reaches only the client `SignalRouter`, which
   sends `FrontendToTurn::Interrupt` over the stream instead of killing `ssh`.
2. The client runs the `connect` -> `ready` handshake from [RFD 157] over child
   `stdin` and `stdout`, and forwards child `stderr` lines to client `tracing`.
3. The transport command (such as OpenSSH or Tailscale SSH) handles
   authentication, encryption, jump hosts, and connection multiplexing
   (`ControlMaster`).

### Workspace and checkout matching across machines

Every workspace-scoped request in [RFD 157] requires `WorkspaceRef { id, root }`
([RFD 114]).
Because one workspace ID can have multiple live checkouts (such as sibling
worktrees) on the remote Host, the client resolves `WorkspaceRef` against the
`list_workspaces` response from the remote Host:

1. **Explicit `--workspace` (`-w <target>`).** The client resolves the target
   directly against the remote `list_workspaces` list by workspace ID, exact
   remote path, fuzzy slug/path picker (`?`), or remote session history (`s` /
   `?s`).
2. **Ambient local checkout (`.jp/.id` present above the current working
   directory).** The client filters the remote `list_workspaces` response to the
   matching `WorkspaceId`:
   - **No live checkouts on Host.** The command fails with an error naming the
     workspace ID and remote Host.
   - **One or more live checkouts on Host.** The client evaluates
     `hosts.<name>.checkout_match` (default: `["remembered", "sole", "ask"]`) in
     order until one step selects a single remote root:
     - `remembered`: Looks up `(host_name, workspace_id, client_root_key) -> {
       remote_root, command_hash }` in `$XDG_DATA_HOME/jp/remote-roots.json` on
       the client (where `command_hash` digests `hosts.<name>.command`).
       If an entry exists whose `command_hash` matches and whose `remote_root`
       appears under `workspace_id` in `list_workspaces`, the client selects
       `remote_root`.
       If an entry exists whose `command_hash` changed or whose `remote_root` is
       no longer live, the client prunes the entry, warns naming the invalidated
       mapping, skips automatic `sole`, `path_hash`, and `basename` steps (so a
       removed remote feature worktree never silently redirects to `main`), and
       proceeds directly to `ask` (or fails when non-interactive or `ask` is not
       configured).
     - `sole`: Selects the remote checkout when `list_workspaces` reports
       exactly one live checkout for `workspace_id`.
     - `path_hash` (opt-in): Compares the 16-character SHA-256 `root_key` of the
       canonical client checkout root against each remote checkout `root_key`.
       No client path is transmitted to the Host.
     - `basename` (opt-in): Matches the final directory name of the client
       checkout root (such as `my-feature`) when exactly one live remote
       checkout of that workspace shares that directory name.
       An ambiguous match across two remote checkouts with the same basename
       falls through to the next step.
     - `ask`: Prompts the user on `/dev/tty` to pick among the live remote
       checkouts for that workspace (pre-selecting any `path_hash` or unique
       `basename` match as the initial cursor position), and saves `(host_name,
       workspace_id, client_root_key) -> { remote_root, command_hash }` in
       `remote-roots.json`.
       In non-interactive mode, the client skips this step.
     - `fail`: Aborts and lists the remote checkouts so the user can pass `-w`.
   - When a workspace has multiple live remote checkouts and selection did not
     come from an explicit `-w <remote_path>`, the client prints `remote:
     <host>:<remote_root>` to the `chrome` channel on `stderr` (suppressed by
     `--quiet`) so the target worktree is always visible.
   - When the user invokes `jp` from a subdirectory inside a matched local
     checkout (`<local_root>/crates/foo`), the client sends the `/`-separated
     relative subdirectory as `rel_cwd` ([RFD 157]) so
     `ExecutionContext::config_cwd` on the remote Host loads nested `.jp.toml`
     files along `<remote_root>/crates/foo`.
     If `rel_cwd` contains `..`, resolves outside `<remote_root>`, or names a
     directory that does not exist under `<remote_root>`, the Host rejects the
     request with an error naming `<remote_root>/<rel_cwd>` rather than silently
     falling back to `<remote_root>` with different configuration.
3. **Outside any local workspace (no `.jp/.id` and no `-w`).** The client uses
   the active remote workspace for the client session (`jp --host <name> w
   use`), falling back to the interactive remote workspace picker when
   interactive or failing when non-interactive ([RFD 087]).

### Translating CLI inputs and terminal interactions

The thin CLI client translates local arguments and terminal interactions into
[RFD 157] protocol messages:

| Local CLI feature                  | Thin client behavior                                                     |
| ---------------------------------- | ------------------------------------------------------------------------ |
| `--cfg NONE` / `WORKSPACE`         | Sends `ConfigDirective::Reset`.                                          |
| `--cfg @path` or existing `./path` | Loads the file on the client (resolving local `extends` before           |
|                                    | serialization) and sends `ConfigDirective::Inline(partial)`.             |
| `--cfg key=value` / `key:=json`    | Parses locally and sends `ConfigDirective::Assign`.                      |
| `--cfg <name>`                     | Sends verbatim as `ConfigDirective::Named` for the remote Host to        |
|                                    | resolve.                                                                 |
| `--attach <rel-in-workspace>`      | Converts lexically to workspace-relative `file:///<rel>` (without        |
|                                    | requiring the file on client disk) and sends `AttachmentInput::Declared` |
|                                    | so the Host resolves it through the checkout's execution environment.    |
| `--attach <outside-workspace>`     | Rejected on the CLI (matching local `jp query` workspace containment     |
|                                    | until explicit external-file attachment syntax lands, so a path typo     |
|                                    | never uploads a personal file outside the workspace).                    |
| `--attach <non-file-uri>`          | Sends `AttachmentInput::Declared` for the Host to resolve.               |
| Piped `stdin`                      | Reads on the client before connecting and includes the text in the       |
|                                    | request.                                                                 |
| `$EDITOR` composition and edits    | Fetches the remote draft via `read_draft`, runs `TerminalEditorBackend`  |
|                                    | locally on a temporary file, and saves via `write_draft` or submits.     |
| Output and `--format`              | Renders `TurnToFrontend` and command responses locally using client      |
|                                    | terminal width, `--format`, and client `style.*`.                        |

#### Cross-machine session identity

Local terminal session keys (`getsid-<pid>` or `hwnd-<handle>`, [RFD 020]) can
collide with PIDs on the remote Host or across two client machines.
On first remote connection, the client generates a random 128-bit client ID in
`$XDG_DATA_HOME/jp/client_id` and prefixes its local session key as
`client-<client_id>-<local_session_key>` in `connect.session_id`.
That gives each terminal tab on the client machine an independent active
conversation and active workspace cursor on the remote Host.
Because the remote Host cannot check process liveness for a remote terminal PID,
these records are stored with unknown liveness and retained under the rules of
[RFD 130].

### Command surface

Built-in commands split into three categories when targeting a remote Host:

- **Executed against the remote Host:** `jp query`, `jp conversation` (`ls`,
  `show`, `print`, `grep`, `use`, `edit`, `fork`, `compact`, `title`,
  `summarize`, `label`, `archive`, `unarchive`, `rm`, `attach`, `kill`), `jp
  workspace` (`ls`, `show`, `use`), `jp attachment` (`add`, `rm`, `ls`,
  `print`), `jp config` (`show`, `set`), and `jp host` (`status`, `stop`).
- **Always local to the client machine:** `jp init`, `jp config fmt`, `jp
  plugin` management commands, and `jp doctor`.
- **Refused on a remote Host:**
  - `jp conversation path`: fails with a diagnostic naming the remote path on
    `<host>`, because the directory does not exist on the client filesystem
    (preventing scripts such as `cd $(jp c path)` from acting on a nonexistent
    local path).
  - `jp provider`: provider logins live in the credential store on the remote
    Host and must be managed on `<host>` directly.
  - External command plugins (`jp ticket`, `jp rfd`, `jp wiki`, `jp review`):
    refused with a message suggesting `ssh <host> jp <command>` or `--host
    local` (see [Non-Goals](#non-goals)).

## Drawbacks

### Connection startup latency per CLI command

Without SSH connection multiplexing, each remote `jp` invocation pays an SSH
handshake (~100 to 300 ms). Configuring OpenSSH `ControlMaster auto` and
`ControlPersist` reduces subsequent commands to ~10 to 20 ms, and documentation
should recommend it.

### Unsynced working trees can diverge

When a developer maintains checkouts on both laptop and remote Host synced via
`rsync` or Git, `--attach src/main.rs` resolves `src/main.rs` through the target
checkout's execution environment on the remote Host so attachment content
matches what tools grep and edit.
If the developer edited `src/main.rs` locally and has not synced yet, the Host
reads its older copy (or reports file-not-found for a new unsynced file).

### Client presentation config ignores workspace-defined styles

Because the client skips local `.jp/config.toml` and renders using its own
user-global `style.*` (plus any `--cfg style.*` passed on the invocation),
presentation settings written in `.jp/config.toml` in a remote workspace do not
affect the local terminal unless fetched from the remote Host (see [Risks and
Open Questions](#risks-and-open-questions)).

## Alternatives

### Forward raw `argv` and stream rendered terminal output

The client could send its raw command-line arguments to the Host and act as a
dumb terminal printing `Print` messages and answering `Compose` prompts.
Rejected because non-CLI frontends (web, macOS, iOS) still require the typed
Host operations of [RFD 157], maintaining both would duplicate the remote API,
and raw `argv` forwarding breaks client-local piped `stdin`, `--cfg
./local.toml`, and local `--format json`.

### Send local workspace config to the Host

The client could run `ConfigPipeline` on its laptop checkout and send the merged
`PartialAppConfig` to the remote Host on every turn.
Rejected because configuration values describe the execution environment
(`localhost` model endpoints, credential profile names, tool scripts, and binary
checksums).
Resolving config from a checkout on one machine while executing tools in a
checkout on another machine causes silent mismatches whenever the two trees
differ.

### Built-in `jp workspace sync` file synchronization

JP could synchronize workspace files between the client and the remote Host
before and after turns.
Rejected because two-way VCS-agnostic file synchronization with conflict
resolution and ignore rules is a standalone problem already solved by `rsync`,
Mutagen, SSHFS, and Git.

### Direct TCP/TLS listener with built-in user authentication

`jp host serve` could listen on a TCP port with token or OAuth login instead of
tunneling `jp host connect` over SSH.
Rejected for `jp` core because SSH already provides authentication, key
management, jump hosts, and encryption without adding network authentication
code or new attack surface to `jp`.

## Non-Goals

- **Remote execution of external command plugins.** Forwarding command plugins
  (`jp ticket`, `jp rfd`, `jp wiki`, `jp review`, `jp serve web`) across
  machines requires deciding how plugin-opened HTTP ports, browsers, and
  `EditFiles` paths cross hosts, and is deferred to a separate RFD.
- **Synchronizing project files between client and Host.** How checkouts on the
  remote Host stay up to date with the client machine is outside JP.
- **Remote `jp provider` authentication flows.** OAuth browser callbacks and
  keychain access run on the machine holding `credentials.json`.
- **Uploading arbitrary client files outside the workspace via `--attach`.**
  [RFD 157] includes `AttachmentInput::Uploaded` for browser/mobile uploads,
  piped input, and future explicit external-file attachment syntax, while CLI
  `--attach <path>` preserves its workspace-containment rule.
- **Non-projected per-conversation presentation settings.** Separating shared
  conversation config from user-local `style.*` overrides belongs to its own
  config RFD.

## Risks and Open Questions

### Shell login noise corrupting `jp host connect` stdout

If a remote user's `.bashrc` or `.zshrc` prints banners on non-interactive SSH
connections, stray bytes before `ready` corrupt the NDJSON stream.
The client parser detects non-JSON leading output before `ready` and reports an
error pointing to non-interactive shell startup output and `ssh -T`.

### Applying remote workspace `style.*` defaults

If users expect the `[style]` settings from a remote persona (such as
`reasoning.display = "hidden"` in `-c committer`) to apply on the remote CLI
client, the client can read the effective `style` subtree for the conversation
from the `StartTurn` / `AttachTurn` response and layer client user-global
`style` overrides on top.
Decide the precedence between conversation `style` and client-local `style`
before implementing this.

### Repurposed Host aliases or checkout directories in `remote-roots.json`

Keying `remote-roots.json` on `(host_name, workspace_id, client_root_key)` with
`command_hash`, verifying `remote_root` against `list_workspaces`, and forcing
re-confirmation when a remembered entry becomes invalid catches deleted remote
worktrees, repointed Host commands, and local directories re-initialized with a
new `.jp/.id`.
If two sibling worktrees remain live and the user wants to rebind a local
directory to a different remote worktree, passing `-w` (or clearing the entry)
overrides the remembered mapping, and the `remote: <host>:<remote_root>` notice
keeps the active binding visible.

## Implementation Plan

### Phase 1: `[hosts]` config, transport spawn, and `--host` flag

Add `[hosts]` to `jp_config` (excluded from conversation snapshots and deltas),
add `--host` / `JP_HOST` global CLI arguments, spawn `hosts.<name>.command` in
its own process group, and wire `jp --host <name> host status` and `jp --host
<name> workspace ls` over the [RFD 157] protocol.
Depends on [RFD 157] Phase 2.
Mergeable independently.

### Phase 2: Bootstrap bypass, checkout matching, `rel_cwd`, and remote sessions

Implement the remote bootstrap path (without running local `ConfigPipeline` or
opening a local `Workspace`), the `checkout_match` resolution ladder
(`remembered` keyed on `(host_name, workspace_id, client_root_key)`, `sole`,
opt-in `path_hash` and `basename`, `ask`, `fail`) with `chrome` notices,
`rel_cwd` forwarding for nested `.jp.toml` resolution, and `client_id`-prefixed
session IDs.
Wire `jp workspace` (`ls`, `show`, `use`) and read-only `jp conversation` (`ls`,
`show`, `print`, `grep`, `use`) commands.
Depends on Phase 1.
Mergeable independently.

### Phase 3: Remote `jp query`, drafts, attachments, and detach

Wire `jp query`, `jp conversation attach` (including `--control` handoff), and
`jp conversation kill` against the remote Host, including local `$EDITOR` draft
round-tripping, `--cfg ./local.toml` inline partial loading, lexical
workspace-relative `--attach` declarations, and `Ctrl+C` / `Ctrl+Z` handling.
Depends on Phase 2 and [RFD 157] Phase 3.
Mergeable independently.

### Phase 4: Remaining built-in mutations and diagnostics

Wire remote `jp conversation` mutations (`edit`, `fork`, `compact`, `title`,
`summarize`, `label`, `archive`, `unarchive`, `rm`), `jp attachment`, and `jp
config` (`show`, `set`), plus refusal diagnostics for `jp conversation path`,
`jp provider`, and external command plugins.
Depends on Phase 2.
Mergeable independently.

## References

- [RFD 157]: Multi-Client Host Daemon; defines `host.sock`, `jp host connect`,
  `StartTurnRequest`, `TurnBroker`, and the Client-to-Host protocol.
- [RFD 020]: Parallel Conversations; terminal session identity derivation.
- [RFD 038]: Config Reset Keywords (`NONE` and `WORKSPACE`).
- [RFD 087]: Session-Scoped Active Workspace; `roots` registry, `root_key`
  SHA-256 hashing, and the workspace selection ladder.
- [RFD 088]: Unified Editor Service and Inline Reply Widget (`EditorBackend`).
- [RFD 114]: Plugin Workspace Scope and Addressing (`WorkspaceRef` and
  `list_workspaces`).
- [RFD 130]: Session Record Retention and Read Surface (unknown-liveness session
  retention).
- [RFD 141]: Conversations Resolve from Their Stored Config.
- [RFD 152]: Frontend-Neutral Turn Loop (`TurnToFrontend` and `FrontendToTurn`).
- `crates/jp_workspace/src/roots.rs`: `root_key` canonical path SHA-256 digest.
- `crates/jp_cli/src/bootstrap.rs` and `crates/jp_cli/src/config_pipeline.rs`:
  Local bootstrap and `--cfg` resolution bypassed in remote client mode.

[RFD 020]: 020-parallel-conversations.md
[RFD 038]: 038-config-reset-keywords.md
[RFD 087]: 087-session-scoped-active-workspace.md
[RFD 088]: 088-unified-editor-service-and-inline-reply-widget.md
[RFD 114]: 114-plugin-workspace-scope-and-addressing.md
[RFD 130]: 130-session-record-retention-and-read-surface.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
[RFD 157]: 157-multi-client-host-daemon.md

