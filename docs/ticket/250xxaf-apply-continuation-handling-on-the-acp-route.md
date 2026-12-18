# Apply continuation handling on the ACP route

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D71
- **Label**: type=bug
- **Parent**: T-1xt7t6v

On the subscription route, `PreparedRequest::new` (`acp/transcript.rs`) calls
`create_request` and discards the `Continuation` it returns.
The two fixes for a response that left an assistant message at the end of the
conversation therefore apply only to the API route:

- **Resume** (T-1zha804): the continued response's reasoning should be stored
  without its signature.
- **Restart** (T-23tak9m): the failed attempt's thinking should be unsigned once
  the restarted response produces content.

ACP maps Claude Code's stream events through the same `map_event` as the API
route (`acp/protocol.rs`), so thinking signatures reach the stored events, and
the transcript JP writes replays them as native blocks.
A restart is allowed on this route when the failed response stored only thinking
(`agent_restart_is_safe` blocks only on a tool call without a result).
Later turns then replay thinking that fails Anthropic's prefix check.

`Continuation::apply` runs in `Anthropic::send`, which the ACP route does not
reach, so the fix belongs where JP turns ACP events into stored events.

RFD D71 lists the subscription route as a non-goal for appended directives; this
ticket covers only the continuation case.

Found in review of #1496.
