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

`record_lost_call` documents the intent: the reason is JP's, so the user gets
the detail and the model gets only what it needs to decide what to do next.
That split is the wanted one.
The user's half goes to a log a default run does not show, and the model's half
describes a different failure.

## Scope

Every `ToolError` an execution returns takes this path, not only a plugin's
failing `exit`: a plugin that breaks the protocol or exits without an outcome,
and probably a local tool whose command can't be started.
The other variants have not been checked one by one.

A call that was lost for real, because the service task died or the connection
dropped, is unaffected and keeps the "may have run" response.

## Fix

- Carry a tool failure the service knows about to the Host as what it is, apart
  from a request that failed in transport.
- Print the reason on stderr, where the user sees it without `-v`.
- Give the assistant a response that says the tool failed to run and does not
  claim the call was lost.
  Whether it may say the tool was not executed depends on the failure: a command
  that never started did not run, and a plugin that exited with an error may
  have.
- Keep the reason out of the assistant's response.
  A plugin ends its run this way for a failure the assistant can't act on, and
  reports one it can act on as a `tool_outcome`.

## Verifying

- A plugin tool call answered with `exit` code 1 and a reason: the reason is on
  stderr, and the recorded response does not say JP lost the call.
- A builtin tool that panics after acting still records the "may have run"
  response (`a_call_lost_after_release_is_not_reported_as_unexecuted`).

Related: T-222tnmg (keeps a plugin's configuration problems out of tool calls
altogether), RFD 072 (tool calls through command plugins).
