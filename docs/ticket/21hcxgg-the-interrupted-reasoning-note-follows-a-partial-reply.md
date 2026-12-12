# The interrupted-reasoning note follows a partial reply

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-12
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=bug

**Starts**: now.
Needs nothing else.

**Not at the same time as** other work in `anthropic.rs`.

`convert_events` in `anthropic.rs` prefixes a user message with
`INTERRUPTED_REASONING_NOTE` ("Your previous turn was interrupted while you were
still reasoning, before you replied.") when omitted reasoning precedes the user
message.
Only assistant content *after* the omitted reasoning clears the flag, so the
note is also added when the assistant already replied earlier in the same turn.
The request then carries the partial reply and, right after it, a note saying
there was no reply.
Because the note is derived on every request, it persists in every subsequent
request in the conversation.

Two ways this happens:

- Interrupt an answer, let JP continue it, interrupt the continuation while it
  is still thinking, and reply.
  `TurnCoordinator` commits the continuation's partial, unsigned reasoning after
  the partial text, and then the reply.
- The same, but the continuation's thinking completes before the stream fails
  and no text follows.
  Since #1457 the continuation's thinking is stored without its signature, so it
  is omitted like partial reasoning.

## Fix

Track whether the assistant has replied since the last user-role block, and add
the note only when it has not:

- user-role content resets the flag to `false`;
- assistant content sets the flag to `true` and clears any pending note;
- omitted reasoning sets the pending note only when the flag is `false`.

A tool result is user-role content, so reasoning interrupted after a tool result
still gets the note.

- [ ] Add a test: signed thinking, partial text, unsigned reasoning, and a user
      reply build a request without the note
- [ ] Add the note only when the assistant has not replied since the last
      user-role block
- [ ] Keep `test_create_request_notes_reasoning_interrupted_by_user` passing
