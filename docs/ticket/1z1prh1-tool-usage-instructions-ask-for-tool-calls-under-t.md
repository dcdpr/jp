# Tool Usage instructions ask for tool calls under -T

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: type=bug

With every user tool disabled (`-T`), a request still carries the built-in
`describe_tools` (locked on, `crates/jp_cli/src/cmd/query/tool/builtins.rs:20`).
Because the tool list is non-empty, `build_sections`
(`crates/jp_cli/src/cmd/query/thread.rs:30`) appends the "Tool Usage" section,
which includes "Even if you've reasoned yourself towards a solution, use any
available tool to verify your answer."

A model following that instruction calls `describe_tools({"tools": []})`, which
describes nothing and costs a full extra round trip.
Observed against OpenAI on a one-shot `-T` query: two requests of about 1.3s
each where one would do.

The section is also sent when `tool_choice` is `none`, where it contradicts the
request.

## Decide

- Whether `describe_tools` belongs in the request when it is the only tool.
  It describes the other tools, so with none enabled it has nothing to say.
- Whether the "Tool Usage" section keys off user tools rather than any tool, and
  is omitted under `tool_choice = none`.

The inquiry backend builds its sections the same way (`turn_loop.rs:1247`), and
its cache prefix is meant to match the main thread, so both call sites change
together.

## Test

A `-T` turn's request has no "Tool Usage" section, and whatever is decided for
`describe_tools` is asserted on the `ChatQuery` the provider receives.

Related: T-1z1pqeb, where `-U` failing to send `tool_choice: none` is what let
this instruction take effect.
