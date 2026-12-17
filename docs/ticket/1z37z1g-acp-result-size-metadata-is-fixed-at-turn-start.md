# ACP result-size metadata is fixed at turn start

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=mcp
- **Label**: llm-provider=anthropic
- **Label**: package=jp_cli
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=bug

`Query` computes `provider.mcp_tool_metadata(&model)` once per turn
(`turn_start.rs`) and bakes it into the MCP service's tool list.
`Anthropic::mcp_tool_metadata` returns `anthropic/maxResultSizeChars = 500000`
only when the model was looked up on the ACP route (`routes_through_acp`), but
`start_query` re-resolves the credential chain on every request.

When a turn starts on an API key and the chain switches to an ACP subscription
mid-turn, Claude Code sees tools without `anthropic/maxResultSizeChars`, so its
default inline limit (50,000 characters) applies.
A response above that, even within the default 256 KB `size_threshold`, is
replaced by a file reference and the turn ends with:

```text
Claude Code replaced tool result … with a file reference; the ACP flow cannot preserve this result inline
```

The opposite switch (ACP to API key) only advertises an annotation the API route
ignores.

RFD 115's per-response ceiling already follows the route:
`QueryStream::tool_response_ceiling` is set per request and the turn loop
rebinds it next to `set_execution`.
The advertised metadata needs the same treatment, so that the size Claude Code
allows inline and the size JP enforces come from the route serving the request,
not the route the model was looked up on.

Options to weigh:

- Advertise `anthropic/maxResultSizeChars` unconditionally for Anthropic models.
  It is a Claude Code annotation; other routes ignore unknown `_meta`.
  This is the simplest option, but it couples the API route's tool list to an
  ACP detail.

- Carry the metadata on `QueryStream` and let the MCP service re-advertise when
  it changes.
  This requires a `tools/list_changed` path that the service may not have.

- [ ] Reproduce with a test where the turn starts with `ToolExecution::Caller`
      and switches to `Agent`, asserting the tool metadata Claude Code receives
      after the switch.

- [ ] Make the advertised metadata follow the route serving the request.

- [ ] Remove the sentence about the 50,000-character limit after a mid-turn
      switch from the "Response Size" section of `docs/features/tools.md`.
