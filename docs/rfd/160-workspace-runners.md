# RFD 160: Workspace Runners

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 159]
- **Required by**: [RFD 161]
- **Summary**: Connects checkouts to local or plugin-backed execution
  environments through operator-owned runner destinations and optional warm
  leases.

## Summary

A workspace runner connects the `jp` Host to a checkout's execution environment
([RFD 159]): either the built-in `local` environment on the Host machine, or an
external `jp-worker` process reached over a byte stream supplied by a runner
plugin (`plugins.runner.<plugin>`).
Runner destinations (`[runners.<name>]`) and checkout routing rules
(`[runners.routing]`) live exclusively in operator-owned configuration layers
(user-global and user-workspace config, never repository files or stored
conversation history), so cloned repositories and shared conversations cannot
weaken isolation or pass Host-executing transport flags.
Runner plugins are a dedicated plugin kind admitted under [RFD 077], with
`jp-runner-ssh` as the first official plugin, defaulting to per-operation
disposal (`lifecycle = "turn"`) with opt-in warm connection pooling (`lifecycle
= "warm"`).

## Motivation

[RFD 159] separates workspace execution (`Environment` and `jp-worker`) from the
trusted JP Host, so tools, third-party `stdio` MCP servers, and workspace file
reads can run inside an isolated machine without exposing `credentials.json` or
durable conversations.

Two pieces remain outside [RFD 159]:

- **Transport diversity.** Reaching an isolated `jp-worker` differs across
  setups: SSH into a Lima or Vagrant VM, `docker run --rm -i` for a disposable
  container, a macOS or Linux OS-sandbox wrapper, or a cloud worker API.
  Hardcoding VM or container lifecycle logic in `jp` couples core releases to
  specific runtimes and cannot cover every hypervisor or orchestrator.
- **Warm reuse versus per-turn disposal.** Starting a new SSH connection,
  `jp-worker`, and `stdio` MCP servers on every turn adds seconds of cold-start
  latency on a persistent VM, whereas a disposable container must be torn down
  at the end of each turn.

## Design

### User-facing behavior

An operator declares named runner destinations and workspace routing in
user-global (`~/.config/jp/config.toml`) or user-workspace
(`$XDG_DATA_HOME/jp/workspace/<slug>-<id>/config.toml`) configuration:

```toml
[runners.vm-a]
plugin = "ssh"
lifecycle = "warm"
options = { host = "springfield", root = "/work/project" }

[runners.routing]
default = "vm-a"
allow_local = false
```

```sh
$ jp query --new "Run cargo check and fix any warnings."
```

- Output, prompts, and interrupts work identically to a local turn ([RFD 152]).
- Tool commands, third-party `stdio` MCP servers, `cmd:` attachments, `file:`
  attachments, and label commands execute on `springfield` in `/work/project`
  ([RFD 159]).
- Conversations, locks, `.jp/config.toml` resolution, and provider credentials
  stay on the Host.
  Commands that only inspect or mutate stored conversation metadata and events
  (such as `jp conversation ls`, `print`, `archive`, and `rm`) open no runner,
  whereas workspace-touching commands (`jp query`, `jp attachment add` /
  `print`, and `jp conversation fork` when `Trigger::Fork` label commands exist)
  acquire the checkout's runner lazily.
- When `[runners.routing]` is unconfigured, checkouts default to `"local"` with
  `allow_local = true`.
- Official runner plugins such as `jp-runner-ssh` install automatically on first
  use from the plugin registry ([RFD 072], [RFD 077]).

For a Vagrant-managed VM, the operator declares the destination in the
workspace's user-workspace config file pointing at an operator-controlled SSH
configuration file (`vagrant ssh-config > ~/.config/jp/vagrant-project.conf`):

```toml
[runners.vagrant]
plugin = "ssh"
lifecycle = "warm"
options = { host = "default", root = "/vagrant", config = "~/.config/jp/vagrant-project.conf" }

[runners.routing]
default = "vagrant"
```

### Operator-owned runner destinations and selection authority

Separating **destination definitions** (`[runners.<name>]`) from **plugin binary
policies** (`[plugins.runner.<plugin>]`) and **requested runner names** prevents
three hazards:

1. **Host command execution through transport options:** Options such as OpenSSH
   `-F <config>` can execute `ProxyCommand` or `LocalCommand` on the Host.
   Repository files and shared conversations must never supply plugin `options`.
2. **Isolation downgrade by shared conversations:** Continuing a colleague's
   projected conversation that ran under `local` must not bypass `allow_local =
   false` on an operator's Host.
3. **Infrastructure drift across pinned conversations:** Replacing a VM or
   changing its hostname updates one `[runners.<name>]` entry rather than every
   historical conversation's `base_config.json`, and multiple destinations
   (`runners.vm-a`, `runners.vm-b`) can use `jp-runner-ssh` with distinct
   options.

Authority rules:

- **Independent operator-policy resolution:** The Host resolves `[runners]` and
  `[plugins.runner]` in a dedicated pass directly from user-global and
  user-workspace configuration files (rejecting `extends` targets outside those
  user-owned roots), independent of the conversation `ConfigPipeline` ([RFD
  038], [RFD 141]).
  `--cfg NONE`, `--cfg WORKSPACE`, `--cfg` assignments or inline partials,
  repository `.jp/config.toml` or `.jp.toml` files, and stored conversation
  snapshots or `ConfigDelta` entries cannot clear, redefine, or contribute to
  `[runners]` or `[plugins.runner]`.
  Both sections are rejected if present in untrusted layers and excluded from
  stored conversation snapshots and `ConfigDelta` entries.

- **Destination fields (`[runners.<name>]`):**

  - `plugin`: Runner plugin name (`jp-runner-<plugin>`).
  - `lifecycle`: `"turn"` (default) or `"warm"` (see [Environment
    leases](#environment-leases)).
  - `exclusive`: Whether concurrent operations on this destination must queue
    rather than share a warm worker (default: `false`).
  - `options`: Opaque key-value table forwarded to `jp-runner-<plugin>` in
    `init`.

- **Selection precedence and fail-closed validation:** The Host determines the
  requested destination from the first matching entry in this order:

  1. Explicit `--runner <name>` flag on the invocation.
  2. Effective `conversation.runner` (holding only a logical destination name)
     when a conversation is targeted; workspace commands without a conversation
     skip this step.
  3. Checkout-specific operator default (`runners.routing.checkouts[<root>]`).
  4. Operator default (`runners.routing.default`).
  5. `"local"`.

  The selected candidate is then validated against operator policy
  (`allow_local` for `"local"`, or presence in `[runners]` and
  `runners.routing.allowed` when `allowed` is set).
  An unauthorized or undefined destination fails immediately before any
  workspace process starts rather than falling back to the next entry.

### The `runner` plugin kind

Runner plugins are a second binary plugin kind alongside `command` plugins ([RFD
072], [RFD 077]):

| Aspect          | Command plugin           | Runner plugin                    |
| --------------- | ------------------------ | -------------------------------- |
| Config path     | `plugins.command.<name>` | `plugins.runner.<plugin>`        |
| Binary name     | `jp-<name>`              | `jp-runner-<plugin>`             |
| Install path    | `.../plugins/command/`   | `.../plugins/runner/`            |
| Registry `type` | `command`                | `runner`                         |
| Authority       | Command plugin protocol  | Startup handshake, then raw byte |
|                 | (conversations, queries) | pass-through to `jp-worker`      |

`plugins.runner.<plugin>` supports the [RFD 077] binary policy fields (with
defaults under `plugins.runner.'*'`):

- **`run`:** `ask` (default), `allow`, or `deny`, backed by the user-global
  plugin approval store and SHA-256 verification before every spawn.
- **`checksum`:** Optional pinned digest (`ChecksumConfig`).
- **`connect_timeout_secs`:** Maximum seconds to wait for `ready` before failing
  startup (default: `120`, or `0` to disable the timeout for long VM image
  builds).
- **`shutdown_timeout_secs`:** Grace period in seconds before killing the plugin
  process group after closing its stream (default: `5`).

Each runner binary embeds a `jp-plugin/v1` manifest with `"kind": "runner"`.
CLI subcommand routing ignores `runner` binaries, and runner destinations reject
`command` binaries.

### Runner startup handshake and pass-through

The Host spawns `jp-runner-<name>` in its own process group, with its working
directory set to the Host checkout `child_cwd` ([RFD 087]), and exchanges a
three-message NDJSON handshake before passing the pipes to `RemoteEnvironment`
([RFD 159]):

| Direction | Message | Payload                                                        |
| --------- | ------- | -------------------------------------------------------------- |
| -> Plugin | `init`  | Handshake version, `options`, `log_level`, Host checkout       |
|           |         | `root`, `workspace_id`, and `worker_release` (matching         |
|           |         | `jp-worker` version plus per-platform download URL and SHA-256 |
|           |         | digest).                                                       |
| <- Plugin | `ready` | Empty acknowledgement once `jp-worker` is connected.           |
| <- Plugin | `exit`  | Human-readable `reason` when no worker could be reached.       |

1. **Opaque byte pass-through:** Immediately after sending `ready`, the plugin
   writes no further framing of its own to `stdout`.
   Its `stdin` and `stdout` become the raw byte stream between the Host and
   `jp-worker`, carrying the multiplexed frames from [RFD 159] (or TLS 1.3
   records wrapping them) unchanged in both directions.
2. **Diagnostics:** The Host captures everything the plugin or its underlying
   transport (`ssh`, `docker`) writes to `stderr` line by line and logs it under
   the `plugin::runner` `tracing` target.
3. **Teardown:** The Host signals teardown by closing the plugin `stdin` pipe.
   If the plugin process has not exited within `shutdown_timeout_secs`, the Host
   terminates its entire process group (Unix) or job object (Windows).

### Environment leases

`CliCtx` ([RFD 113]) holds the process-wide `Environment` lease pool alongside
its MCP server lease pool, so isolated execution works in standalone `jp query`,
in long-running plugin hosts (`jp serve web`, `jp serve chat`), and in `jp host
serve` ([RFD 157]) without requiring [RFD 157] to land first:

- **`lifecycle = "turn"` (default):** Each turn or workspace command acquires a
  dedicated runner instance and tears it down immediately when that operation
  finishes.
  Defaulting to `"turn"` ensures JP never reuses an execution connection, its
  `jp-worker` process, or the child processes and `stdio` MCP servers it spawned
  across operations; whether the underlying guest OS and working files persist
  depends on the runner (`docker run --rm -i` destroys the container, whereas
  SSH into a persistent VM leaves guest disk files intact).
- **`lifecycle = "warm"` (opt-in):** In any long-lived Host process holding
  `CliCtx` across turns (`jp serve web`, `jp serve chat`, or `jp host serve`
  from [RFD 157]), the runner plugin, `jp-worker`, and any `stdio` MCP servers
  leased inside that environment ([RFD 159]) stay alive after an operation ends
  until an idle timeout with zero active consumers expires or the Host process
  exits (a standalone one-shot CLI command exits with `CliCtx` when its
  operation finishes).
  Warm leases are keyed by `(workspace_id, host_root, destination_name,
  plugin_name, admitted_plugin_sha256, canonical_options_json,
  expected_worker_identity)`.
  Every lease acquisition also re-verifies current `[runners.routing]` policy
  (`allowed`, `allow_local`, and `exclusive`): changing destination options,
  routing permissions, plugin admission, or a pinned worker identity invalidates
  or blocks reuse of any connection established under earlier policy.
  When `exclusive = true`, concurrent operations targeting the same warm
  destination wait for the active lease holder rather than sharing the worker.
- **`local`:** Target `"local"` (when permitted by `allow_local`) returns
  `LocalEnvironment` ([RFD 159]) directly in-process with no plugin spawn.

### Workspace selection and checkout rules

On the Host, `--workspace` and the launch directory select a Host checkout
containing `.jp/`, from which the Host loads configuration and conversations.
The runner connects to the execution checkout where `jp-worker` runs.
During the worker handshake ([RFD 159]), the Host verifies that `.jp/.id` in the
execution checkout matches the Host workspace ID.

### `jp-runner-ssh`

`jp-runner-ssh` is the first official runner plugin:

| Option   | Meaning                                                       |
| -------- | ------------------------------------------------------------- |
| `host`   | SSH destination (`user@host` or `~/.ssh/config` host alias).  |
| `root`   | Absolute or `~`-relative checkout path on the remote machine. |
| `config` | Optional path (`~`-expanded or absolute) to an operator-owned |
|          | `ssh_config` file passed as `ssh -F <config>`.                |

On startup, `jp-runner-ssh`:

1. Invokes `ssh -T -o BatchMode=yes` so missing host keys or password prompts
   fail immediately on `stderr` rather than hanging an unattended turn.
2. Probes the remote target platform (`uname -sm`) and checks for an installed
   `jp-worker` matching `init.worker_release` by SHA-256.
   If the binary is absent or outdated, `jp-runner-ssh` downloads or streams the
   matching platform binary from `worker_release`, verifies its SHA-256 digest,
   and installs it under `~/.local/share/jp/bin/jp-worker`.
3. Runs `exec jp-worker --root <root>`, emits `ready` to the Host, and forwards
   bytes bidirectionally until EOF.

## Drawbacks

### Second plugin kind in configuration and discovery

Adding `PluginKind::Runner` extends `PluginsConfig`, manifest scanning, the
registry schema, and `jp plugin` (`list`, `install`, `update`) with a second
binary category.

### Orphaned remote processes on abrupt network loss

If an SSH TCP connection drops without delivering EOF to the remote `sshd`
immediately, `jp-worker` on the remote host remains alive until `sshd` closes
its pipe (`ServerAliveInterval` / `TCPKeepAlive`), at which point `jp-worker`
kills its child process groups and exits.

## Alternatives

### Store runner options and placement directly in pinned conversation config

`plugins.runner.<plugin>.options` and `conversation.runner =
"plugin.runner.ssh"` could participate in repository `.jp/config.toml` and
pinned conversation configuration.
Rejected because a cloned repository or shared projected conversation could pass
Host-executing options (such as OpenSSH `-F` `ProxyCommand`) to an approved
runner plugin, downgrade an isolated workspace back to `local`, and freeze old
VM hostnames inside `base_config.json` across every historical conversation.

### Separate `execution.toml` file outside `jp_config`

Operator-owned runner bindings could live in a standalone `~/.config/jp/
execution.toml` parser outside `AppConfig`.
Rejected because enforcing user-layer provenance and projection exclusion on
`[runners]` inside `jp_config` provides the same operator authority while
retaining `schematic` validation, JSON Schema generation, and `jp config show`.

### Reuse `command` plugins (`plugin.command.<name>`)

A command plugin could gain a runner mode.
Rejected because command plugins have full workspace query and turn-delegation
access and claim top-level CLI subcommands, whereas a runner plugin is strictly
a byte-stream transport invoked by `[runners.<name>]`.

### Built-in shell command template in `jp` core

Configure `conversation.runner_command = "ssh host jp-worker --root /work"`
directly in `jp_config` without a plugin kind.
Rejected because binary admission ([RFD 077]), automatic `jp-worker` version
installation, and non-stdio transports (such as cloud worker WebSockets) belong
in versioned plugins rather than user-maintained shell one-liners.

### Plugin returns a command for `jp` to spawn

Have the plugin return `["ssh", "..."]` and exit instead of staying in the byte
path.
Rejected because transports that bridge non-process streams (WebSockets, TLS
relays, cloud APIs) have no single OS command to return.

## Non-Goals

- **End-to-end cryptographic verification across untrusted relays.** Layering
  post-quantum mutual TLS over the runner byte stream so neither the runner
  plugin nor network hops can read or tamper with worker frames belongs to a
  companion RFD.
  Publicly shipping external runner plugins in a release requires that mutual
  TLS layer to be active; unencrypted pass-through is restricted to internal
  Phase 2 loopback development tests.

  > [!TIP]
  > [RFD 161] wraps runner byte streams in post-quantum TLS 1.3 with ML-DSA-65
  > public-key fingerprint checks, exchanging fingerprints during the runner
  > handshake by default and supporting optional key pinning.

- **Provisioning VMs or containers inside `jp` core.** Provisioning commands
  (such as `jp vm up`) can ship as a companion command plugin alongside a runner
  plugin.

- **Mid-turn reconnection.** If a runner stream drops mid-turn, the turn fails
  at the disconnected tool or file operation and keeps events persisted up to
  the previous checkpoint.

## Risks and Open Questions

### Shared-mount write exposure

When a local VM mounts the Host checkout directory read-write (such as Vagrant's
default `/vagrant` share), tools inside the VM can modify `.jp/config.toml`,
nested `.jp.toml` files, relative `extends` targets, `.git/hooks`, Host scripts,
or projected conversation files that the Host later loads or executes ([RFD
159]).
Setup guides must distinguish shared mounts (blast-radius containment for
trusted repositories, with `.jp/` and `.git/hooks` mounted read-only) from
adversarial isolation (an unshared clone inside the VM with changes pulled back
as reviewed diffs).

### Publishing `jp-worker` artifacts in the release pipeline

`init.worker_release` supplies per-platform URLs and SHA-256 digests for
`jp-worker`.
The release pipeline ([RFD 122], [RFD 123]) must publish static `jp-worker`
binaries alongside official plugins.
During local development, an optional `plugins.runner.<name>.worker_binary` path
or a pre-installed remote `jp-worker` on `$PATH` bypasses the download when
versions match.

### Remote shell startup output

Non-interactive SSH commands run through the remote user's login shell, where a
noisy `.bashrc` or `.profile` printing text before `exec jp-worker` corrupts the
first frame.
`jp-runner-ssh` can emit a distinct sentinel line immediately before `exec
jp-worker` and discard leading banner bytes (or fail with a diagnostic naming
the stray shell output).

## Implementation Plan

### Phase 1: `[runners]` destinations, independent policy loading, and `"local"`

Add `[runners]` and `[runners.routing]` resolved from user-global and
user-workspace files independently of `ConfigPipeline` (surviving `--cfg NONE` /
`WORKSPACE` and excluded from conversation snapshots/deltas), `--runner` /
`conversation.runner` 5-step selection and validation, and the `CliCtx`
environment lease pool ([RFD 113]) wrapping `LocalEnvironment` ([RFD 159]).
Depends on [RFD 159].
Mergeable independently.

### Phase 2: `PluginKind::Runner` and pass-through handshake

Add `plugins.runner` (restricted to user-owned config layers),
`PluginKind::Runner` manifest discovery, registry entries, and [RFD 077]
admission.
Wire `lifecycle` (`turn` default and `warm` opt-in), `exclusive`,
`connect_timeout_secs`, and the `init`/`ready`/`exit` pass-through launcher to
`RemoteEnvironment`.
Test with a local loopback runner plugin spawning `jp-worker` on the same host.
Depends on Phase 1.
Mergeable independently.

### Phase 3: `jp-runner-ssh` and user guide

Implement `jp-runner-ssh` (`crates/plugins/runner/ssh`), `jp-worker` release
manifest wiring, setup guides for SSH, Lima, and Vagrant VMs (contrasting
unshared clones with read-only `.jp/` shared mounts), and the `Runner` glossary
entry in `W-00dxybd`.
Gate external runner distribution on the companion mutual TLS RFD.
Depends on Phase 2.
Mergeable independently.

## References

- [RFD 159]: Workspace Execution Environment (`Environment`,
  `RemoteEnvironment`, and `jp-worker`).
- [RFD 038] and [RFD 141]: Config Reset Keywords (`NONE`, `WORKSPACE`) and
  stored conversation configuration resolution.
- [RFD 072] and [RFD 077]: Command plugins, plugin kinds, registry schema, and
  binary admission.
- [RFD 087]: Session-Scoped Active Workspace (`child_cwd`).
- [RFD 113]: Context Decomposition and resource lease pooling.
- [RFD 122] and [RFD 123]: Release pipeline and binary distribution.
- [RFD 152]: Frontend-Neutral Turn Loop.
- [RFD 157]: Multi-Client Host Daemon.
- `crates/jp_plugin/src/registry.rs` and
  `crates/jp_cli/src/cmd/plugin/admission.rs`: Existing plugin registry and
  admission implementation.

[RFD 038]: 038-config-reset-keywords.md
[RFD 072]: 072-command-plugin-system.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 087]: 087-session-scoped-active-workspace.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
[RFD 122]: 122-release-pipeline.md
[RFD 123]: 123-distributing-the-jp-binary.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
[RFD 157]: 157-multi-client-host-daemon.md
[RFD 159]: 159-workspace-execution-environment.md
[RFD 161]: 161-secure-runner-connections.md


