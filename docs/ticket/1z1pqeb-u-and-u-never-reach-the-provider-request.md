# -u and -U never reach the provider request

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=bug

`jp q -U` sends `tool_choice: "auto"`, and `-u NAME` does not force the named
tool.
The flags parse (`no_tool_use: true` shows in the trace's `Received arguments`
line), but the provider request carries the configured `assistant.tool_choice`.

Observed with `jp -q --no-interactive --no-cfg --cfg FILE -w DIR --no-persist -F
json q -n -E -T -U -R -s 'command' -- ...` against OpenAI: the request payload
had `"tool_choice":"auto"` and the model called `describe_tools`, costing a
second round trip.
Setting `assistant.tool_choice = "none"` in the config file sends `"none"`.

## Cause

`Query::run_locked` resolves the turn's `ToolChoice` from the flags
(`effective_tool_choice`, `crates/jp_cli/src/cmd/query.rs:337`) but only uses it
to select MCP servers.
`TurnInputs` instead reads `cfg.assistant.tool_choice`, which does not include
CLI flag overrides:

- `crates/jp_cli/src/cmd/query/turn_start.rs:349` derives the forced tool for
  `tool_definitions` from `cfg.assistant.tool_choice`, so `-u NAME` on a
  disabled tool omits it from the tool list.
- `turn_start.rs:407` passes `cfg.assistant.tool_choice` to the turn loop.

#935 (`480b010d6`) passed the computed `ToolChoice` to the turn.
#962 (`ea186ac4f`, extracting `TurnInputs`) reverted to reading
`cfg.assistant.tool_choice`.

## Fix

Pass the resolved `ToolChoice` into `TurnInputs::collect` and use it for both
the forced tool and the turn loop.
The plugin dispatch path builds `TurnInputs` too; check what `ToolChoice` it
should pass.

- [ ] Failing test: under `-U`, the `ChatQuery` sent to the provider has
      `ToolChoice::None`
- [ ] Failing test: `-u NAME` for a disabled tool reaches the provider as
      `ToolChoice::Function(NAME)` with the tool in the tool list
- [ ] Pass the resolved `ToolChoice` through `TurnInputs`
