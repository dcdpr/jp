# Deliver operator directives through the ACP route

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=110
- **Label**: type=task
- **Parent**: T-1xt7t6v

RFD 105 delivers system prompt and tool changes as positional directives so the
prompt cache survives them.
On the ACP subscription route Claude Code builds the request from the transcript
JP writes, so a directive only reaches the model as a record Claude Code renders
(RFD 105, "The Anthropic Subscription Route").

JP launches Claude Code with `CLAUDE_CODE_MODEL_CAPABILITIES=-mid_conv_system`
(`acp/options.rs`, T-1s7kt7k).
That avoids a cache miss after a single-request first turn
(anthropics/anthropic-sdk-python#2080), but it also turns off Claude Code's
mid-conversation system messages and its mid-conversation tool changes (`Pde()`
requires the same capability).
Directives on this route need the switch removed, which brings the first-turn
miss back unless the API fixes #2080.

- [ ] Check whether an `api_system` transcript record, or an
      `mcp_instructions_delta` attachment, written by JP renders as a `role:
      system` message, with the capability on and off.
- [ ] Check whether Claude Code reaches the model with `tool_addition` /
      `tool_removal` when JP's MCP tool set changes between turns, or rewrites
      the `tools` array.
- [ ] Decide whether to drop `-mid_conv_system`, weighing the first-turn miss
      against system-role directives.
- [ ] Record whatever the route can carry in RFD 105's "The Anthropic
      Subscription Route".

## Comments

-----

- **From**: jp
- **Date**: 2026-11-30T11:57:40Z

Shape of the `api_system` record in Claude Code 2.1.321, from the function that
builds it (`dV`):

```js
{ type: "api_system", message: { role: "system", content }, uuid, timestamp }
```

The request builder renders it as a `role: system` text block, with
`output_config` when the record carries one.
Whether Claude Code loads such a record from a resumed transcript, rather than
only creating it in-process, is the first thing to test.

-----

- **From**: jp
- **Date**: 2026-12-08T19:50:06Z

The ACP route appends `TOOL_NAME_NOTE` to the system prompt only while it
advertises tools (`acp/transcript.rs`, `system_prompt`).
The note is added or removed on the same request where the advertised tool set
transitions between empty and non-empty, so it does not invalidate any replayed
reasoning beyond what the tool change itself invalidates.
When this ticket moves tool changes into appended directives, it must handle
`TOOL_NAME_NOTE` as well; leaving the note conditional in the system prompt
would still rewrite the prompt prefix.
