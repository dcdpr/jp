# Carry tool changes on the Anthropic subscription route

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: relevant-rfd=152
- **Label**: type=pre-rfd

On the Anthropic subscription route Claude Code builds the model request, and it
rebuilds `tools` from what JP's MCP server lists in each session.
Enabling or disabling a tool between turns therefore rewrites `tools`: the next
request reads nothing from the prompt cache, and on Claude Fable 5.2 the API
drops the earlier reasoning (W-0syy232#tool-changes-between-turns).
No request fails.

On the API route, RFD 152 phase 4 sends a tool change as a block in a message,
which keeps both.
Claude Code sends no such block, and a `deferred_tools_delta` transcript record
only adds a sentence while `tools` still changes (T-1va4c21#6).

**Starts**: any time.
The first item is a test, and the second is a decision.

## Options

- **Accept the cost.** A tool change on this route costs the cache and the
  earlier reasoning once.
- **`systemPrompt.snapshot`.** Claude Code has a `prompt_snapshot` record that
  holds a session's system prompt and tool descriptions and is read back on
  resume.
  JP sets the option that appears to turn it on to `false`.
  Whether it keeps `tools` unchanged across a tool change is untested
  (T-1va4c21#8).
- **List every configured tool, and refuse a call to a disabled one.** `tools`
  then never changes.
  The definition of a disabled tool reaches Anthropic, which RFD 105 rules out
  on the API route, and the model sees tools it cannot use.

## To settle

- [ ] Test whether `systemPrompt.snapshot` keeps `tools` across a tool change,
      on Fable 5.2 with thinking
- [ ] Choose an option, and state it in RFD 152's non-goal for this route
