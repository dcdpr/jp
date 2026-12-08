# A continued response's reasoning is rejected next turn

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D31
- **Label**: type=bug
- **Parent**: T-1xt7t6v

**Starts**: now.
Needs nothing else.

**Not at the same time as** other work in `anthropic.rs`.

On a Claude model with preserved thinking, the request after a continued
response is rejected, and the repair removes reasoning from the conversation.

A response is continued when a stream fails or is interrupted after partial
output, and JP sends a new request to finish it.
`create_request` in `anthropic.rs` then finds an assistant message at the end of
the conversation, leaves that message's thinking out (`drop_trailing_thinking`),
and appends `CONTINUE_MESSAGE` as a user message.
Neither change is stored.
The reasoning of the continuation is stored with its signature, so the next
request sends it back after content that differs from what it was produced
after: the `Continue` message is gone, and the thinking that was left out is
back.

## Checked

Against `claude-fable-5-2` on 2026-12-08, with
`thinking.block_binding.prefix_mismatch_behavior = "error"`:

| Request                                                               | Answer                                                                                   |
| --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| The turn after a continued response, with the continuation's thinking | 400: `Content that preceded this block when it was created is missing from this request` |
| The same turn, without the continuation's thinking                    | 200                                                                                      |
| The turn after that                                                   | 200, with thinking, and no `input_transformations`                                       |

## Fix

Record the reasoning of a response to a request that carries `CONTINUE_MESSAGE`
without its signature.
`convert_event` leaves reasoning without a signature out of every request, so
that reasoning is still shown and stored, and is not sent back.
The thinking the interrupted response completed before it was cut keeps its
signature.

- The same holds for a `redacted_thinking` block of the continuation.
- `chain` already discards the reasoning of the continuation it sends after
  `max_tokens`.

RFD D31 describes the rule under "Text JP adds for one request".

- [ ] Add a test: after a continued response, the next request holds the
      interrupted response's thinking and not the continuation's
- [ ] Record the continuation's reasoning without its signature
- [ ] Record on Fable 5.2: a continued response, then two more turns, with no
      rejected request
