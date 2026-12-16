# Replace MCP server arguments across layers by default

- **Status**: In Progress
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=150
- **Label**: type=enhancement
- **Parent**: T-23q7807

A layer that sets `providers.mcp.<server>.arguments` should replace the earlier
list rather than append to it, so a layer that points a server at another
command doesn't keep arguments written for the old one.
An old checkout's workspace config running `sh -c "… exec bookworm mcp"`, under
a user-workspace config setting `command = "bookworm"` and `arguments =
["mcp"]`, started `bookworm -c "<script>" mcp`.

PR #1464 implements the flip.
Rebase it after the first-value merge, delta writer, and `config set +=`
siblings land; its `delta_opt_replacing_vec` goes away with the delta writer
fix.

Also from the PR review: the `arguments` doc comment promises that a layer
changing `command` never inherits arguments, but a layer that leaves `arguments`
out keeps the earlier list.
State that a layer setting `arguments` replaces it, `arguments = []` clears it,
and omitting it keeps the earlier list, so it should be set whenever `command`
changes.
The commit message makes the same overstatement.

Breaking change: a layer that relied on appending needs `strategy = "append"`.
Conversation deltas recorded before the flip that only grew the arguments stored
just the tail and resolve to it; version-aware reading of stored events is RFD
144's scope.
