# A streaming phase rewrites an unchanged conversation

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=storage
- **Label**: package=jp_cli
- **Label**: package=jp_workspace
- **Label**: type=bug

A one-shot query logs `Flushed conversation to disk.` twice back to back at the
end of its streaming phase, 0.1ms apart.

The turn loop flushes when a streamed event commits something
(`crates/jp_cli/src/cmd/query/turn_loop.rs:970`), and its comment says why it
skips other events: "writing the whole conversation to record no change is pure
cost on a long one."
The phase-end flush (`turn_loop.rs:1073`) writes whenever the scope is dirty,
and every provider event marks it dirty: each goes through
`conv.update_events(|stream| handle_llm_event(...))` (`turn_loop.rs:931`), and
`ConversationMut::update_events` sets the flag unconditionally
(`crates/jp_workspace/src/conversation_lock.rs:432`).
A final `Finished` or an empty `done` chunk is enough to make the phase-end
flush rewrite the whole conversation.

Not yet confirmed: whether handling `Finished` changes the stream in some case
(turn bookkeeping, a refusal popping content).
If it does, that case must keep its write.

## Fix

Mark the scope dirty only when the stream changed, for example by having
`handle_llm_event` report whether it mutated the stream, or by an
`update_events` variant that takes the dirty decision from its callback.

## Test

A counting writer: a turn that streams one message writes the conversation once
after the content commits, and the phase-end flush writes nothing.
