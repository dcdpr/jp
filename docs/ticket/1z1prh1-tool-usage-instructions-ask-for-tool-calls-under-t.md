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
Observed against OpenAI on a one-shot `-T` query: two requests of about 1.3 s
each where one would do.

The section is also sent when `tool_choice` is `none`, where it contradicts the
request.

## Decide

- Whether `describe_tools` belongs in the request when it is the only tool.
  It describes other tools, so with no other tools enabled it has nothing to
  describe.
- Whether the "Tool Usage" section should be gated on user tools rather than any
  tool, and omitted when `tool_choice` is `none`.

The inquiry backend builds its sections the same way
(`crates/jp_cli/src/cmd/query/turn_loop.rs:1247`), and its cache prefix is meant
to match the main thread, so both call sites change together.

## Test

Assert on the `ChatQuery` sent to the provider that a `-T` turn omits the "Tool
Usage" section, and assert the chosen `describe_tools` behavior.

Related: T-1z1pqeb (`-U` failing to send `tool_choice: none` allowed this
instruction to trigger a tool call).

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T15:12:33Z

T-1zgv8kv removed the `Tool Usage` section: `build_sections` returns only the
sections and instructions of the config.
That settles the second question under Decide, and the instruction quoted above
is gone from every request.

Still open: whether `describe_tools` belongs in the request when it is the only
tool.
Whether a `-T` query still costs a second request has not been measured since.
