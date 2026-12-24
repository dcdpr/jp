# A retried response replays the failed attempt's thinking

- **Status**: Done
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

- [x] Report from `create_request` that thinking was removed from a trailing
      assistant message, and use the report in place of `is_continuation`
- [x] Yield the patch that unsigns the removed thinking before the first event
      of the retry
- [x] Add a test verifying that after the retry, the next request includes
      thinking from the retry and omits thinking from the failed attempt
- [x] Re-record the scenario and verify there is no rejected request and no
      dropped block

RFD D71 describes the rule for a continued response under "Text JP adds for one
request".
Add this case to it with the fix.

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T16:21:27Z

Implemented "Unsign A".
The two recordings are still open, because they need `RECORD=1` and an API key.

## What the code does

- `continuation::continue_trailing_assistant` holds the handling of a trailing
  assistant message that used to sit in `create_request`
  (`drop_trailing_thinking` and the `Continue` message).
  It returns `Option<Continuation>`, which `create_request` passes on as a
  fourth value.
  - `Restart { superseded }`: the message held only thinking and was removed.
    `superseded` holds one patch per removed block, built by `thinking_repair`.
  - `Resume`: the message is sent, followed by the `Continue` message.
  - `None`: no trailing assistant message, or a model with prefill.
- `send` calls `Continuation::apply` on the response stream.
  `is_continuation` and its text check are gone.
- For a `Restart`, the patch is yielded directly before the first `Event::Part`,
  not before the request is sent.
  A retry that is rejected or fails before it produces content yields no patch,
  so A keeps its signature and is still valid where it is stored.

## `StreamRetryState::record_patch`

The patch counts as progress when it is recorded.
The part that follows it is the first provider event of the cycle, so the turn
loop calls `stream_retry.reset()` on it, which drops the record before a
`FinishReason::Retry` can use it.
`test_a_patch_followed_by_content_does_not_authorize_a_rebuild` pins this: with
the part removed from the mock's batch, the rebuild is authorized and the test
fails.

Yielding the patch before the request is sent would have authorized one rebuild
that changes nothing: a repair with a no-op patch would be resent once, because
A is already absent from the request.

## Recording

`test_restarted_response_keeps_later_requests_valid` is written and has no
cassette, so it fails until it is recorded:

```sh
RECORD=1 just test -p jp_llm test_restarted_response_keeps_later_requests_valid --no-capture
```

The scenario has not run against the API, so it may need adjusting.
Two things to know:

- The retry is byte-identical to the first request, and replay answers identical
  requests with the first response recorded for them (`serve_mock` in the
  httpmock fork takes the first matching mock).
  The test sets `max_tokens` before the retry to tell the two requests apart.
- For the first checklist item (which error the API returns without the fix),
  remove the `record_patches` line from the test and record.
  The second turn then panics in `ask` with the repair's notice, which names the
  rejection: "the conversation before it changed" is `bound to a different
  conversation`, and "it no longer matches the original response" is `cannot be
  modified`.

RFD D71 describes the case under "A response that starts over", and says it is
not yet checked against the API.

-----

- **From**: jp
- **Date**: 2026-12-18T18:24:52Z

Recorded `test_restarted_response_keeps_later_requests_valid` on
`claude-fable-5-2` with `error` on 2026-12-18.
The patch works, so the ticket closes with "Unsign A".

## What the recording shows

| Request        | Thinking sent                         | Answer                                          |
| -------------- | ------------------------------------- | ----------------------------------------------- |
| 1. First turn  | None                                  | 200, thinking A and text                        |
| 2. The retry   | None: A is removed                    | 200, thinking B and text                        |
| 3. Second turn | B                                     | 200, with thinking, `input_transformations: []` |
| 4. Third turn  | B and the thinking of the second turn | 200, `input_transformations: []`                |

No request was rejected or repaired, and the API dropped no block.
A's signature appears in no request.

## Replay

Request 2 differs from request 1 only in `max_tokens` (32,000 against 128,000),
which the test sets so that replay can tell the two apart.
Without that config delta, replay answers the retry with the first response, and
the test fails at `record_patches`: the patch then changes two events, not one.

The limit stays set from the retry onward, so every replayed block (B and the
thinking of the second turn) was produced under the `max_tokens` it is replayed
under.
The recording does not show whether `max_tokens` is part of the prefix check,
and does not depend on it.

## Checklist

Two items are removed from the checklist:

- **"Record on Fable 5.2 with `error` [...] Note which error the API returns."**
  The scenario is recorded, with the patch applied.
  The request that replays A and B together was never sent to the API.
  Which error it returns is still not known, and that B fails the check after A
  still rests on Anthropic's documentation.
  To find out, remove the `record_patches` line from the test and record it: the
  second turn then panics with the repair's notice, which names the rejection.
- **"If the patch cannot be made to work [...]"** The patch works, so B keeps
  its signature and no `[A, tool_use]` request was recorded.

RFD D71 has the checked requests under "A response that starts over".
