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
holds anything else JP stores: while a tool call's arguments stream, or between
two blocks.
That thinking (A) is already in the conversation with its signature.
JP sends the request again, and the new response brings thinking of its own (B).
Every later request then sends A and B side by side, although no response ever
held both.

## How it happens

- `create_request` in `anthropic.rs` removes the thinking of a trailing
  assistant message (`drop_trailing_thinking`).
  A message that held only thinking is then empty and is removed, so the retry
  ends with the same user message as the request that failed.
- No `Continue` message is added, so `continuation::is_continuation` (#1457) is
  false and B keeps its signature.
- `convert_events` merges both attempts into one assistant message: `[A, B,
  tool_use]`.

A partial tool call is never stored (`EventBuilder::peek_partial_events`), and
unsigned partial reasoning is left out of the request.
Either one leaves A alone in the trailing message.

#1457 covers the other case, where the failed response also holds text: the
retry then ends with the `Continue` message, and its thinking is stored without
a signature.

## What the API does with it

Read from Anthropic's documentation, not recorded.

Each thinking block must follow the same previous thinking block as when it was
produced.
B was produced without A before it, so B fails the prefix check.

- On the five models that get `drop_block` (T-1xtdncy), the API drops B from
  every later request.
  The model keeps the reasoning of the attempt that failed and loses the
  reasoning behind the answer it gave.
- With `error` (recorded tests), and on models without `block_binding`, the
  request is rejected once and the repair strips the turn's thinking.
  Whether the API answers with `bound to a different conversation` or with
  `cannot be modified` is not known.

No request fails for good in either case.

## Fix

Two candidates.
Both need `create_request` to report that it removed thinking from a trailing
assistant message.
That report also replaces matching the `Continue` text in
`continuation::is_continuation`.

### Unsign A (recommended)

The request that failed and its retry are the same request, so the response to
send back is the retry's: `[B, tool_use]`.
Later requests are then what they would have been had the first attempt never
happened.

A is already stored, so the provider yields an `Event::Patch` that removes A's
signature, without a `FinishReason::Retry`.
`thinking_repair::thinking_patch` builds that patch.
A stays in the conversation and on screen.

- `jp query` records a patch when it arrives: `handle_llm_event`
  (`interrupt/signals.rs`), whose one caller is the turn loop.
- `jp conversation summarize` keeps a patch only with a `Retry`.
  It, title generation, and tool inquiries each end their request with a new
  user message (`start_turn`), so none of them resumes an assistant message.
- `StreamRetryState::record_patch` counts the patch as progress for the next
  rebuild.
  Check that it cannot authorize a rebuild that changed nothing.

### Unsign B

Treat the retry as #1457 treats a continuation.
This is the smaller change, and it keeps the wrong block: later requests send A
in front of a tool call or text that B produced.
Whether the API accepts A there is not known.

## Work

- [ ] Record on Fable 5.2 with `error`: a first answer cut back to its signed
      thinking, the retry, and two more turns.
      Note which error the API returns today
- [ ] Report from `create_request` that thinking was removed from a trailing
      assistant message, and use the report in place of `is_continuation`
- [ ] Yield the patch that unsigns the removed thinking before the retry's first
      event
- [ ] Add a test: after the retry, the next request holds the retry's thinking
      and not the failed attempt's
- [ ] Record the scenario again: no rejected request and no dropped block
- [ ] If the patch cannot be made to work, record a request that sends `[A,
      tool_use]`, and unsign B instead

RFD D71 describes the rule for a continued response under "Text JP adds for one
request"; add this case to it with the fix.

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
