# A retried response replays the failed attempt's thinking

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D71
- **Label**: type=bug
- **Parent**: T-1xt7t6v

**Starts**: after #1457 merges (T-1zha804).

**Not at the same time as** other work in `anthropic.rs`.

A stream can fail after a `thinking` block is complete and before the response
produces any other stored event (for example, while tool call arguments are
streaming or between two blocks).
That `thinking` block (A) is already stored in the conversation with its
signature.
JP sends the request again, and the retried response produces its own `thinking`
block (B).
Every subsequent request then replays A and B side by side, even though no
single response ever contained both.

## How it happens

- `create_request` in `anthropic.rs` removes `thinking` blocks from a trailing
  assistant message (`drop_trailing_thinking`).
  A message that held only thinking is then empty and is removed, so the retry
  ends with the same user message as the request that failed.
- No `Continue` message is added, so `continuation::is_continuation` (#1457) is
  false and B keeps its signature.
- `convert_events` merges both attempts into one assistant message: `[A, B,
  tool_use]`.

A partial tool call is never stored (`EventBuilder::peek_partial_events`), and
unsigned partial reasoning is omitted from the request.
Either case leaves A alone in the trailing assistant message.

#1457 covers the other case, where the failed response also contains text.
In that case, the retry ends with the `Continue` message and its thinking is
stored without a signature.

## What the API does with it

This behavior is based on Anthropic's documentation and has not been verified
with a recorded test.

Each thinking block must follow the same previous thinking block as when it was
produced.
B was produced without A before it, so B fails the prefix check.

- On the five models configured with `drop_block` (T-1xtdncy), the API drops B
  from every later request.
  The model keeps the reasoning from the failed attempt and loses the reasoning
  behind the answer it actually produced.
- With `error` (recorded tests), and on models without `block_binding`, the
  request is rejected once and the repair strips thinking from the turn.
  Whether the API answers with `bound to a different conversation` or with
  `cannot be modified` is not known.

Neither case causes a permanent request failure.

## Fix

There are two candidate fixes.
Both require `create_request` to report when it removes thinking from a trailing
assistant message.
That signal also replaces the `Continue` text check in
`continuation::is_continuation`.

### Unsign A (recommended)

The failed request and its retry send the same input, so later requests should
replay only the retry response: `[B, tool_use]`.
Later requests then match what they would have sent if the first attempt had
never happened.

A is already stored, so the provider yields an `Event::Patch` that removes A's
signature, without a `FinishReason::Retry`.
`thinking_repair::thinking_patch` builds that patch.
A stays in the conversation and on screen.

- `jp query` records a patch as soon as it arrives via `handle_llm_event`
  (`interrupt/signals.rs`), which is called only by the turn loop.
- `jp conversation summarize` only keeps a patch alongside a
  `FinishReason::Retry`.
  Summarization, title generation, and tool inquiries each end their request
  with a new user message (`start_turn`), so none of them resumes an assistant
  message.
- `StreamRetryState::record_patch` counts the patch as progress for the next
  rebuild.
  Check that it cannot authorize a rebuild that changed nothing.

### Unsign B

Treat the retry as #1457 treats a continuation.
This is the smaller change, but it keeps the wrong block.
Later requests replay A before a tool call or text that B produced, and it is
unknown whether the API accepts A there.

## Work

- [ ] Record on Fable 5.2 with `error`: a first response truncated to its signed
      thinking, the retry, and two more turns.
      Note which error the API returns
- [ ] Report from `create_request` that thinking was removed from a trailing
      assistant message, and use the report in place of `is_continuation`
- [ ] Yield the patch that unsigns the removed thinking before the first event
      of the retry
- [ ] Add a test verifying that after the retry, the next request includes
      thinking from the retry and omits thinking from the failed attempt
- [ ] Re-record the scenario and verify there is no rejected request and no
      dropped block
- [ ] If the patch cannot be made to work, record a request that sends `[A,
      tool_use]`, and unsign B instead

RFD D71 describes the rule for a continued response under "Text JP adds for one
request".
Add this case to it with the fix.

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
