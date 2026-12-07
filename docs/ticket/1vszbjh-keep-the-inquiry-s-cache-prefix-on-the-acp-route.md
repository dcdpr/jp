# Keep the inquiry's cache prefix on the ACP route

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-01
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_cli
- **Label**: package=jp_llm
- **Label**: type=enhancement

A tool inquiry sends its parent turn's tool definitions with `ToolChoice::None`,
so its request shares the turn's prompt cache prefix
(`crates/jp_cli/src/cmd/query/tool/inquiry.rs`, the `tools` field).
On the HTTP route that works: the API keeps the tools in the prefix and refuses
to call them.

On the ACP route it does not.
Claude Code has no tool-choice option: any listed tool can be called, and calls
can only be denied after the model invokes them.
So `PreparedRequest::new`
(`crates/jp_llm/src/provider/anthropic/acp/transcript.rs`) advertises no tools
for `ToolChoice::None`, and the session registers no `jp` MCP server.
Tool definitions sit at the start of the cached prefix, so an ACP inquiry likely
shares nothing with its turn and reads the whole conversation history uncached.

The alternative is to keep the `jp` server registered for inquiry sessions and
have JP's permission callback (every `mcp__jp__*` call already goes through it)
reject any tool call during an inquiry.
That restores the cache hit but makes `ToolChoice::None` best effort: if the
model still attempts a tool call, it costs a denied call and an extra
round-trip, and the inquiry path must handle tool calls.
The inquiry prompt already instructs the model not to call tools, so this should
be rare, though it is not yet tested.

- [ ] Record an ACP inquiry with tools under the current behavior and note its
      `cache_read` and `cache_creation` tokens
- [ ] Record the same inquiry with the `jp` server kept and calls denied, and
      compare
- [ ] If this yields a cache hit, make `PreparedRequest::tools` carry the
      parent's tools for inquiries and deny calls in the permission callback;
      the tool-name note follows `PreparedRequest::tools` and needs no change
- [ ] Add a test for a tool call made during an inquiry: verify it is denied and
      the inquiry still produces its answer
