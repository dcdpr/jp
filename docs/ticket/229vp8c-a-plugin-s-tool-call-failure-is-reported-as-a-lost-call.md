# A plugin's tool-call failure is reported as a lost call

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-13
- **Label**: domain=mcp
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: package=jp_mcp
- **Label**: relevant-rfd=072
- **Label**: relevant-rfd=109
- **Label**: type=bug

A command plugin that ends a tool call with a failing `exit` has its reason
dropped: the assistant is told the call was lost, and the user finds the reason
only in the log.

`jp-ticket` and `jp-wiki` end a call this way when their options can't be read,
because the assistant can't fix the configuration:

```json
{"type":"exit","code":1,"reason":"`plugins.command.ticket.options.assistant` must be a name on one line."}
```

What follows was traced by reading the code, and has not been reproduced:

- The assistant receives `Tool 'ticket_create' may have run, but JP lost the
  call before its result arrived. Check whether its effects took place before
  calling it again.` JP did not lose the call: the plugin answered it with a
  failure and a reason.
- The reason is logged at `warn` (`Tool call could not be completed.`), which a
  run without `-v` does not show.

## Why

- `parse_plugin_output` (`jp_mcp::server::command`) turns the failing `exit`
  into `ToolError::CommandPluginFailed`, carrying the reason.
- `attempt` (`jp_mcp::server::service`) returns every `ToolError` as
  `Attempt::Failed`, which leaves the service as `ServiceError::Tool`.
- The MCP endpoint answers the Host's request with an internal error
  (`protocol_error` in `jp_mcp::server::http`).
- The Host reads any failed request that is not a lost connection as
  `ExecutorError::Transport`, and because the tool had been released, reports
  `ExecutorResult::OutcomeUnknown`.
- `ToolCoordinator::record_lost_call` logs the error and records the "may have
  run" response.

`record_lost_call` documents the intended split: JP shows the detailed reason to
the user and gives the model only what it needs to decide its next step.
However, the user's detail currently goes to a `warn` log hidden without `-v`,
and the model's message describes a lost call rather than a failed tool.

## Scope

Every `ToolError` returned during execution takes this path, not only a plugin's
failing `exit`: a plugin that breaks the protocol or exits without an outcome,
and likely a local tool whose command cannot start.
The other variants have not been checked individually.

A genuinely lost call (because the service task died or the connection dropped)
is unaffected and keeps the "may have run" response.

## Fix

- Propagate known tool execution failures from the service to the Host
  separately from transport errors.
- Print the failure reason on stderr so the user sees it without `-v`.
- Return an assistant response stating that the tool failed to run rather than
  claiming the call was lost.
  Whether it can state that the tool did not execute depends on the failure: a
  command that never started did not run, whereas a plugin that exited with an
  error may have.
- Keep the internal failure reason out of the assistant's response.
  A plugin exits with a failure code for errors the assistant cannot resolve,
  and reports actionable errors via `tool_outcome`.

## Verifying

- A plugin tool call answered with `exit` code 1 and a reason: the reason is on
  stderr, and the recorded response does not say JP lost the call.
- A builtin tool that panics after acting still records the "may have run"
  response (`a_call_lost_after_release_is_not_reported_as_unexecuted`).

Related: T-222tnmg (keeps a plugin's configuration problems out of tool calls
altogether), RFD 072 (tool calls through command plugins).
