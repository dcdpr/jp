# -u and -U never reach the provider request

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=bug

`jp q -U` sends `tool_choice: "auto"`, and `-u NAME` forces nothing.
The flags parse (`no_tool_use: true` shows in the trace's `Received arguments`
line), but the provider request carries the configured `assistant.tool_choice`.

Observed with `jp -q --no-interactive --no-cfg --cfg FILE -w DIR --no-persist -F
json q -n -E -T -U -R -s 'command' -- ...` against OpenAI: the request payload
had `"tool_choice":"auto"` and the model called `describe_tools`, costing a
second round trip.
Setting `assistant.tool_choice = "none"` in the config file sends `"none"`.

## Cause

`Query::run_locked` resolves the turn's choice from the flags
(`effective_tool_choice`, `crates/jp_cli/src/cmd/query.rs:337`) but only uses it
to pick MCP servers.
`TurnInputs` then reads the config instead, which by design never holds the
flags:

- `turn_start.rs:349` derives the forced tool for `tool_definitions` from
  `cfg.assistant.tool_choice`, so `-u NAME` on a disabled tool leaves it out of
  the tool list.
- `turn_start.rs:407` passes `cfg.assistant.tool_choice` to the turn loop.

#935 (`480b010d6`) passed the computed choice to the turn.
#962 (`ea186ac4f`, extracting `TurnInputs`) went back to reading `cfg`.

## Fix

Carry the resolved `ToolChoice` into `TurnInputs::collect` and use it for both
the forced tool and the turn loop.
The plugin dispatch path builds `TurnInputs` too; check what choice it should
pass.

- [ ] Failing test: under `-U`, the `ChatQuery` the provider receives has
      `ToolChoice::None`
- [ ] Failing test: `-u NAME` for a disabled tool reaches the provider as
      `ToolChoice::Function(NAME)` with the tool in the list
- [ ] Thread the resolved choice through `TurnInputs`
