# Support persistent reasoning on GPT-6.3 Astra

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-11
- **Label**: domain=llm
- **Label**: llm-provider=openai
- **Label**: package=jp_config
- **Label**: package=jp_llm
- **Label**: relevant-rfd=118
- **Label**: relevant-rfd=119
- **Label**: type=pre-rfd

Persistent reasoning lets GPT-6.3 Astra work on one task for up to 24 hours,
retrying and checking its own work, in place of a fixed reasoning effort.
It is in beta, and OpenAI says the API may change.

Source: <https://developers.openai.com/api/docs/guides/persistent-reasoning>.

A request enables it with `reasoning.experimental.persistent.deadline = "24h"`
(the only value), leaves `reasoning.effort` unset, and includes the hosted
`clock` tool.
The response carries timing items: `reasoning_deadline` (with a `reason` of
`activated`, `turn_start`, or `updated`), `current_time_reminder`, and
`clock_call` / `clock_call_output` pairs that JP does not answer.
Because JP is stateless (`store: false`), it must replay all of these items in
order with the rest of the output, and repeat the `reasoning` settings and
`clock` tool on every continuation.

Two request fields need care on this path:

- `truncation` is not supported with persistent reasoning, but `create_request`
  in `openai.rs` sends it as `auto` or `disabled` on every platform request.
  The persistent path must omit it.
- `include: ["reasoning.encrypted_content"]` must be sent from the first
  request, so JP has the encrypted reasoning to replay with a tool result.
  `create_request` sends it only when `custom_reasoning_config` resolves a
  reasoning config from `reasoning`.
  Persistent reasoning leaves `effort` unset, so the configuration option that
  enables it must resolve as enabled reasoning, or `include` is omitted.

## To settle

- How a user selects it.
  It replaces the effort level rather than adding to it, so it may be a
  `reasoning` value of its own, but it exists on one model and may change.
- Where the timing items and `clock` calls live in the conversation stream so
  they replay verbatim.
  This is provider-executed activity, as in RFD 118 and RFD 119.
- What a 24-hour turn means for JP's streaming timeouts, retries, and
  interrupts, and whether it needs background mode (`background: true` with
  polling) instead of one open stream.
- How an expired deadline is reported.
  The response ends with status `incomplete` and reason
  `reasoning_deadline_exceeded`, and a tool result returned after the deadline
  is rejected with HTTP 400 unless it is followed by a `configuration_update`
  item that renews the deadline.
  We need to decide whether JP renews automatically or prompts the user.
- Whether mid-turn steering, which needs the WebSocket transport, is in scope.

The pinned `openai-responses-rs` fork has no `experimental` field on
`ReasoningConfig` and no `clock` tool type.
