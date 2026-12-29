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

A command plugin can only act in the checkout `jp` was started in.
The host has one checkout loaded, and no request says which checkout it means.
A long-running plugin such as `jp review serve` therefore can't find the other
git worktrees of its workspace, or run turns in them.

This ticket lets a plugin name a root of its own workspace on each request.
It builds a part of RFD 114, without waiting for RFD 113.
Reaching other workspaces stays in RFD 114.

## Protocol

A root is named by its **root key**, the hash of the checkout's canonical path
that the roots registry already uses (`jp_workspace::roots`, RFD 087).
The field is called `root_key`, because `root` in `init` is already a path.

```json
{ "type": "list_roots", "id": "1" }

{ "type": "roots", "id": "1", "data": [
  { "root_key": "3fa9c1d27b604e18", "name": "main", "path": "/home/lisa/jp/main" },
  { "root_key": "b81e07c45a92df36", "name": "feature-x", "path": "/home/lisa/jp/feature-x" }
] }

{ "type": "query", "id": "2", "root_key": "b81e07c45a92df36", "conversation": "jp-c17650000000", "content": "..." }
{ "type": "read_config", "id": "3", "root_key": "b81e07c45a92df36" }
```

- **`init`** gains the root key of the plugin's own root.
  A plugin tool call needs it there, because it is a process of its own that
  can't send requests to the host.
- **`list_roots`** answers with the live roots of this workspace: the key to
  store and to send in requests, the directory name to show to people, and the
  path to work with files in.
- **`query`, `compact`, `read_config`, and `list_configs`** require `root_key`,
  since their result depends on the root.
  So do the requests that find a conversation through a root's store:
  `list_conversations`, `read_events`, `archive_conversation`, `set_title`,
  `read_draft`, and `write_draft`.
  `interrupt` names none, as the Host section says, and neither do `compose`,
  `edit_files`, `print`, and `log`, which reach the terminal and not a root.

### The field is required

A plugin that leaves `root_key` out would otherwise act on the wrong checkout
without anyone noticing, which is why RFD 114 rejects a default.

The protocol version bump alone does not protect old plugins: the host only
refuses a plugin that needs a *newer* protocol.
The host also ends the plugin's session when a message fails to parse (`invalid
plugin message` in `message_loop`).
So the host accepts the message, sees that `root_key` is missing, and answers
that request with an error telling the user to update the plugin.
A plugin that never sends these requests, such as `jp path`, keeps working.

`jp-review`, `jp-rfd`, `jp-serve-chat`, `jp-serve-web`, and `jp-vite` send at
least one of them, and are updated in the same change.

### Files and commands

A plugin reads and writes files, and runs commands such as `git`, in another
root by itself, using the path from `list_roots`.
Requests for these would hide the path but protect nothing: a plugin runs as the
user and can read the disk already, and `init` carries the path of its own root.

The path is for use while the plugin runs.
A plugin stores the root key and shows the name, so that paths don't end up in
files that are committed or shared.

## Host

A turn collects what it needs first (`prepare_turn`, `TurnInputs::collect`) and
then runs as a task that doesn't read `Ctx` again.
Only the first half has to use the other root's workspace, storage backend,
execution context, and MCP client.
`run_query` already swaps the config in and out around it.
A turn in a second root confirmed it: `Roots::enter` swaps those four into
`Ctx`, with the recovery backend that goes with the storage backend, for as
long as one request is answered, and the turn's task runs on what it collected.

- Open a root when a request first names it, and refuse keys that are not live
  roots of this workspace.
- Resolve config from the root's own files, for new and existing conversations.
- Spawn MCP servers in the root's directory, with a client per root, and stop
  them when the root's last turn ends.
  This holds for the launch root too, whose servers used to run until the plugin
  exited.
- Store titles and summaries that arrive after a turn (`LateWrites`) through the
  root the turn ran in.
- Interrupts stay addressed by conversation.

## Tasks

- [x] Try a turn in a second root first, to confirm the host change is as small
      as it looks
- [x] Root key in `init`, and `list_roots`
- [x] `root_key` on the requests that depend on a root, with the error for
      plugins that leave it out
- [x] Per-root MCP servers and late writes
- [x] Update the five plugins
- [x] Test two turns running at once in different roots: each uses its own
      files, config, and MCP servers
- [x] Update RFD 114 where this differs: requests name a root by key instead of
      by path, and plugins with `single` scope name one too
