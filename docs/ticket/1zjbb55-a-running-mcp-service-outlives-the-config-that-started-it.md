# A running MCP service outlives the config that started it

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=mcp
- **Label**: package=jp_cli
- **Label**: package=jp_mcp
- **Label**: type=bug

`jp_mcp::Client` keys running services by server id, and `set_servers` replaces
the config map without touching them.
A long-running host, such as a command plugin serving several conversations
through `prepare_turn` in `crates/jp_cli/src/cmd/plugin/dispatch.rs`, therefore
keeps the first service it started under a name, even when a later
conversation's pinned config gives that name a different `command`, `arguments`,
`url`, or transport.
That conversation's tool calls go to the server another conversation configured.

The HTTP transport (PR #1413) records on the running service whether it is
reached over HTTP, so JP metadata never reaches a remote server whatever the
current config says.
Which server the call reaches at all is still decided by the first config, for
`stdio` and `http` alike.

The fix is a decision about what identifies a running service: the server id
alone, or the id together with the config it was started from, with a service
per distinct config and a rule for when an unused one stops.
