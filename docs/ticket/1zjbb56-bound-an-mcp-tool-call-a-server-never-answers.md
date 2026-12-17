# Bound an MCP tool call a server never answers

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=mcp
- **Label**: package=jp_mcp
- **Label**: type=enhancement

An upstream MCP tool call (`jp_mcp::Client::call_tool`) has no deadline.
The handshake and the tool listing are bounded by the server's
`startup_timeout_secs`, but a `tools/call` a server accepts and never answers
waits until the user interrupts the turn or the tool's cancellation token fires.

After PR #1413 no map lock is held across the call, so a stalled call no longer
blocks other conversations in a plugin host; it only stalls its own turn.
What is left is choosing a deadline policy: a per-server or per-tool
`call_timeout_secs`, what the model is told when it fires, and how a deadline
coexists with tools that legitimately run for many minutes and report progress.
The same policy should apply to `stdio` and `http` servers.
