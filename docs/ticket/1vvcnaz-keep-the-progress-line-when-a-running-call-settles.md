# Keep the progress line when a running call settles

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-01
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=follow-up

`style.tool_call.progress.keep` (PR #1412) writes its `⏱ Ran for …` line from
`ToolCoordinator::end_progress`, which only `on_completed` and `on_failed` call.
A released call can also end through `settle`/`close` without passing through
either:

- `on_inquired` with an error: the assistant could not answer a running tool's
  question;
- `ToolEvent::Unanswered`: the user pressed Esc at a running tool's question, or
  the prompt failed;
- `route`: a secret question with no prompt to ask it at;
- `settle_lost`: the connection to the JP MCP Server was lost.

When that call is the last one running, `finish` releases the row through
`clear_progress` and no line is written, although the batch was not interrupted.
The row is still erased, so nothing stale is left on screen; the line is just
missing.

The fix is one call: in `ToolCoordinator::close`, call `end_progress` for a
released call before it is marked done.
`end_progress` already returns early on a cancelled batch, so the interrupt
menu's stop and restart still leave no line.
`finish_progress` does nothing once the row is released, so the calls in
`on_completed` and `on_failed` stay; they must run before the result is
rendered.

- [ ] End the progress row in `close` for a released call
- [ ] Coordinator test: one delayed call whose question goes to an inquiry
      backend that fails, asserting the exact screen including the line
- [ ] Decide whether an Esc at a running tool's question counts as an
      interruption, and make the `keep` doc say which
