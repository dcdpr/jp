# Let plugins work in other roots of their workspace

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: package=jp_plugin
- **Label**: package=jp_workspace
- **Label**: relevant-rfd=072
- **Label**: relevant-rfd=113
- **Label**: relevant-rfd=114
- **Label**: type=feature

A command plugin can act only in the checkout where `jp` was started.
The host loads one checkout, and no protocol request specifies a target
checkout, so a long-running plugin such as `jp review serve` cannot discover
other git worktrees of its workspace or run turns in them.

This ticket lets a plugin target any live root of its workspace on each request.
It implements single-workspace addressing from RFD 114 without waiting for RFD
113; cross-workspace addressing remains in RFD 114.

## Protocol

Each root is identified by its **root key**, the truncated SHA-256 hash of its
canonical path used by the roots registry (`jp_workspace::roots`, RFD 087).
The wire field is `root_key` because `workspace.root` in `init` is already a
filesystem path.

```json
{ "type": "list_roots", "id": "1" }

{ "type": "roots", "id": "1", "data": [
  { "root_key": "3fa9c1d27b604e18", "name": "main", "path": "/home/lisa/jp/main" },
  { "root_key": "b81e07c45a92df36", "name": "feature-x", "path": "/home/lisa/jp/feature-x" }
] }

{ "type": "query", "id": "2", "root_key": "b81e07c45a92df36", "conversation": "jp-c17650000000", "content": "..." }
{ "type": "read_config", "id": "3", "root_key": "b81e07c45a92df36" }
```

- **`init`** includes `workspace.root_key` for the launch root.
  Tool-call plugin processes need it in `init` because they cannot send
  `list_roots` requests to the host.
- **`list_roots`** returns the live roots of the launch workspace: `root_key` to
  persist and send in requests, `name` (directory basename) to display, and
  `path` for runtime file access.
- **`query`, `compact`, `read_config`, and `list_configs`** require `root_key`,
  along with requests that look up conversations through a root store:
  `list_conversations`, `read_events`, `archive_conversation`, `set_title`,
  `read_draft`, and `write_draft`.
  `interrupt` omits `root_key`, as do `compose`, `edit_files`, `print`, and
  `log`, which operate on the terminal rather than a root.

### The field is required

If `root_key` defaulted to the launch checkout, a plugin that omitted it by
mistake would silently act on the wrong checkout, which is why RFD 114 requires
it explicitly.

Bumping the protocol version does not protect older plugins because the host
only rejects plugins requiring a *newer* protocol, and parse failures terminate
the plugin session (`invalid plugin message` in `message_loop`).
Instead, the host deserializes requests with a missing `root_key` as empty and
returns an error advising the user to update the plugin.
Plugins that send no root-scoped requests, such as `jp path`, continue to work
unchanged.

`jp-review`, `jp-rfd`, `jp-serve-chat`, `jp-serve-web`, and `jp-vite` send at
least one root-scoped request and are updated in the same change.

### Files and commands

Plugins read and write files and run commands such as `git` directly in another
root using the `path` from `list_roots`.
Proxying filesystem access through host requests would not add isolation because
plugins already run as the user and receive their launch root path in `init`.

Plugins use `path` only at runtime, persisting `root_key` and displaying `name`
so machine-local paths do not leak into committed or shared files.

## Host

A turn collects its inputs (`prepare_turn`, `TurnInputs::collect`) before
spawning a task that no longer reads `Ctx`.
Only the collection phase needs the target root's workspace, storage backend,
execution context, recovery backend, and MCP client.
`Roots::enter` swaps those five fields into `Ctx` for the duration of a single
request, restoring the launch root on drop, while the spawned turn task runs on
the collected inputs.

- Open each root lazily on first request, and reject keys that do not match a
  live root of the launch workspace.
- Resolve configuration from the target root's files for both new and existing
  conversations.
- Spawn MCP servers in the target root's working directory with one client per
  root, stopping servers when the last active turn in that root finishes.
  This also applies to the launch root, stopping its servers between turns
  instead of keeping them alive until the plugin exits.
- Persist late titles and summaries (`LateWrites`) through the root where the
  turn ran.
- Keep `interrupt` addressed by conversation ID.

## Tasks

- [x] Prototype a turn in a second root to confirm the host change stays small
- [x] Add `root_key` to `init` and implement `list_roots`
- [x] Require `root_key` on root-scoped requests and return an update error when
      omitted
- [x] Add per-root MCP server leases and route late writes by root key
- [x] Update the five built-in plugins
- [x] Test concurrent turns in two roots using independent files, config, and
      MCP servers
- [x] Update RFD 114 to use `root_key` addressing across both `single` and
      `multi` plugin scopes
