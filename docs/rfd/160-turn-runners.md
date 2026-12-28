# RFD 160: Turn Runners

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 159]
- **Summary**: Connects the Host to a local or plugin-backed execution
  environment and pools warm runner leases across turns by default.

## Summary

A runner connects the `jp` Host to a workspace execution environment ([RFD
159]): either the built-in `local` environment on the Host machine, or an
external `jp-worker` process reached over a byte stream supplied by a runner
plugin (`plugins.runner.<name>`).
Runner plugins are a dedicated plugin kind admitted under [RFD 077], with
`jp-runner-ssh` as the first official plugin.
`conversation.runner` selects the runner, and the Host pools warm runner
connections across turns by default, with a per-turn mode for disposable
sandboxes.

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

A workspace or user config declares runner options and selects the runner on
`conversation.runner`:

```toml
[conversation]
runner = "plugin.runner.ssh"

[plugins.runner.ssh.options]
host = "springfield"
root = "/work/project"
```

```sh
$ jp query --new "Run cargo check and fix any warnings."
```

- Output, prompts, and interrupts work identically to a local turn ([RFD 152]).
- Tool commands, third-party `stdio` MCP servers, `cmd:` attachments, and
  `file:` attachments execute on `springfield` in `/work/project` ([RFD 159]).
- Conversations, locks, `.jp/config.toml` resolution, and provider credentials
  stay on the Host.
  Commands that do not run a turn (such as `jp conversation ls`) do not start a
  runner.
- `conversation.runner` defaults to `"local"` and is pinned in the conversation
  configuration like other `conversation.*` fields.
- Official runner plugins such as `jp-runner-ssh` install automatically on first
  use from the plugin registry ([RFD 072], [RFD 077]).

For a Vagrant-managed VM alongside a repository checkout, set `config` to the
generated SSH config file.
After `vagrant up`, `jp query` runs turns inside the VM:

```toml
[conversation]
runner = "plugin.runner.ssh"

[plugins.runner.ssh.options]
host = "default"
root = "/vagrant"
config = ".jp/vagrant-ssh.conf"
```

### The `runner` plugin kind

Runner plugins are a second binary plugin kind alongside `command` plugins ([RFD
072], [RFD 077]):

| Aspect          | Command plugin           | Runner plugin                    |
| --------------- | ------------------------ | -------------------------------- |
| Config path     | `plugins.command.<name>` | `plugins.runner.<name>`          |
| Binary name     | `jp-<name>`              | `jp-runner-<name>`               |
| Install path    | `.../plugins/command/`   | `.../plugins/runner/`            |
| Registry `type` | `command`                | `runner`                         |
| Authority       | Command plugin protocol  | Startup handshake, then raw byte |
|                 | (conversations, queries) | pass-through to `jp-worker`      |

`plugins.runner.<name>` supports the standard [RFD 077] policy fields (with
defaults under `plugins.runner.'*'`):

- **`run`:** `ask` (default), `allow`, or `deny`, backed by the user-global
  plugin approval store and SHA-256 verification before every spawn.
- **`checksum`:** Optional pinned digest (`ChecksumConfig`).
- **`lifecycle`:** `"warm"` (default) or `"turn"` (see [Environment
  leases](#environment-leases)).
- **`connect_timeout_secs`:** Maximum seconds to wait for `ready` before failing
  startup (default: `120`, or `0` to disable the timeout for long VM image
  builds).
- **`shutdown_timeout_secs`:** Grace period in seconds before killing the plugin
  process group after closing its stream (default: `5`).
- **`options`:** Opaque key-value table forwarded to the plugin in `init`.

Each runner binary embeds a `jp-plugin/v1` manifest with `"kind": "runner"`.
CLI subcommand routing ignores `runner` binaries, and `conversation.runner`
rejects `command` binaries.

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

In a long-lived Host (`jp host serve` from [RFD 157], which backs foreground `jp
query`, `jp serve web`, and remote CLI clients), opening a runner creates an
`Environment` lease in the Host environment pool, keyed by `(workspace_id,
host_root, runner_name, canonical_options_json)`:

- **`lifecycle = "warm"` (default):** When a turn finishes, the runner plugin,
  `jp-worker`, and any `stdio` MCP servers leased inside that environment ([RFD
  159]) stay alive while the Host remains active.
  They close automatically after an idle timeout with zero active turns
  (matching [RFD 113] and [RFD 157]) or when the Host shuts down.
  Consecutive turns in the same conversation pay zero SSH or MCP startup cost.
- **`lifecycle = "turn"`:** Each turn acquires a dedicated runner instance and
  closes it immediately when the turn ends.
  Use this mode for disposable per-turn sandboxes (`docker run --rm -i`).
- **`local`:** `conversation.runner = "local"` returns `LocalEnvironment` ([RFD
  159]) directly in-process with no plugin spawn.

### Workspace selection and checkout rules

On the Host, `--workspace` and the launch directory select a Host checkout
containing `.jp/`, from which the Host loads configuration and conversations.
The runner connects to the execution checkout where `jp-worker` runs.
During the worker handshake ([RFD 159]), the Host verifies that `.jp/.id` in the
execution checkout matches the Host workspace ID.

### `jp-runner-ssh`

`jp-runner-ssh` is the first official runner plugin:

| Option   | Meaning                                                          |
| -------- | ---------------------------------------------------------------- |
| `host`   | SSH destination (`user@host` or `~/.ssh/config` host alias).     |
| `root`   | Absolute or `~`-relative checkout path on the remote machine.    |
| `config` | Optional path (relative to Host checkout root or absolute) to an |
|          | `ssh_config` file passed as `ssh -F <config>`.                   |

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

### Reuse `command` plugins (`plugin.command.<name>`)

A command plugin could gain a runner mode.
Rejected because command plugins have full workspace query and turn-delegation
access and claim top-level CLI subcommands, whereas a runner plugin is strictly
a byte-stream transport invoked by `conversation.runner`.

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
- **Provisioning VMs or containers inside `jp` core.** Provisioning commands
  (such as `jp vm up`) can ship as a companion command plugin alongside a runner
  plugin.
- **Mid-turn reconnection.** If a runner stream drops mid-turn, the turn fails
  at the disconnected tool or file operation and keeps events persisted up to
  the previous checkpoint.

## Risks and Open Questions

### Shared-mount `.jp/` write exposure

When a local VM mounts the Host checkout directory read-write (such as Vagrant's
default `/vagrant` share), tools inside the VM can modify `.jp/config.toml` or
`.git/hooks`, which the Host later reads or executes.
Setup documentation for VMs and containers must instruct users to mount `.jp/`
and `.git/hooks` read-only or use a separate clone inside the VM, and official
provisioning helpers should configure those read-only mounts by default.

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

### Phase 1: Environment pool and `conversation.runner = "local"`

Add `conversation.runner` (defaulting to `"local"`) and the Host environment
lease pool wrapping `LocalEnvironment` ([RFD 159]).
Depends on [RFD 159].
Mergeable independently.

### Phase 2: `PluginKind::Runner` and pass-through handshake

Add `plugins.runner`, `PluginKind::Runner` manifest discovery, registry entries,
and [RFD 077] admission.
Wire `lifecycle` (`warm` and `turn`), `connect_timeout_secs`, and the
`init`/`ready`/`exit` pass-through launcher to `RemoteEnvironment`.
Test with a local loopback runner plugin spawning `jp-worker` on the same host.
Depends on Phase 1.
Mergeable independently.

### Phase 3: `jp-runner-ssh` and user guide

Implement `jp-runner-ssh` (`crates/plugins/runner/ssh`), `jp-worker` release
manifest wiring, and setup guides for SSH, Lima, and Vagrant VMs (including
read-only `.jp/` mount examples).
Depends on Phase 2.
Mergeable independently.

## References

- [RFD 159]: Workspace Execution Environment (`Environment`,
  `RemoteEnvironment`, and `jp-worker`).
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

[RFD 072]: 072-command-plugin-system.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 087]: 087-session-scoped-active-workspace.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
[RFD 122]: 122-release-pipeline.md
[RFD 123]: 123-distributing-the-jp-binary.md
[RFD 152]: 152-frontend-neutral-turn-loop.md
[RFD 157]: 157-multi-client-host-daemon.md
[RFD 159]: 159-workspace-execution-environment.md


