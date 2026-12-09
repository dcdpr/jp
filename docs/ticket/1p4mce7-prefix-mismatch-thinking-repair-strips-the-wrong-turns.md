# Prefix-mismatch thinking repair strips the wrong turns

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-20
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=bug

Claude Fable 5.2 rejects a request when a replayed `thinking` block follows
content that changed since the block was produced:

```text
messages.89.content.0: Invalid `signature` in `thinking` block. The block is bound to a different conversation. Remove the block, or set `thinking.block_binding.prefix_mismatch_behavior` to "drop_block". [...] A message older than `messages.0.content.2` differs from when this block was created.
```

`classify_thinking_rejection` in `crates/jp_llm/src/provider/anthropic.rs` reads
this as `InvalidSignature`, and `build_thinking_patches` then repairs it wrongly
in two ways.

## The position is read as a turn index

`resolve_turn_position` treats `messages.N` as a logical-turn index, where an
assistant's whole tool loop counts as one turn.
That convention comes from an earlier incident, pinned by `INCIDENT_SHAPE` in
`anthropic_tests.rs`, where the API named `messages.9.content.88` in a
99-message request.

For this error the API names an index into the `messages` array.
Message 89 of the rejected request was `[thinking, tool_use, tool_use]`, the
first assistant message of the newest turn.
The request held 13 logical turns, so turn 89 did not resolve and the repair
fell back to the oldest thinking block.

A smaller index is worse: it can resolve to an unrelated turn that holds
thinking, and that turn is stripped with no fallback to flag the miss.

## One turn is stripped per round

The repair strips the thinking of one assistant turn and asks for a rebuild.
A prefix mismatch invalidates the named block and every thinking block after it,
so the next request is rejected for the next turn.
Anthropic's manual recipe is to remove the named block and every `thinking` and
`redacted_thinking` block after it, or all of them when the position can't be
trusted.

## Observed

2026-11-20, API key, `claude-fable-5-2`, a 95-message request whose first user
message held an attachment that changed between `jp query` invocations.
The API named `messages.89.content.0` in six consecutive rejections.
JP stripped the turns starting at messages 1, 29, 37, 71 and 75 before it
reached 89.
That is 31 blocks stripped, and the API had named none of the first 28.
The overlay is unconditional, so those 28 blocks are omitted from every later
request.

Six rounds fit under `MAX_CONSECUTIVE_REBUILDS` (10).
A conversation with more than ten thinking-bearing turns before the named block
aborts the turn with `LimitReached`.
Any change to the first message, `system`, or `tools` triggers the rejection: a
date attachment at midnight, or a JP release that rewords a tool description.

## Fix

- [x] Classify `bound to a different conversation` as its own rejection, tested
      before the generic signature match
- [x] Read its position as an index into `request.messages`
- [x] Strip the named block and every later thinking block in one patch set, or
      every thinking block when the position is unusable
- [x] Tell the user how many reasoning blocks were dropped and why
- [x] Verify against the API: one rejected request per `jp query` while an
      attachment changes on every invocation

T-0q1k0j4 tracks avoiding the 400 in the first place.
This ticket is about the repair that runs once the 400 has happened.

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation

## Comments

-----

- **From**: jp
- **Date**: 2026-11-23T15:46:36Z

Verified against the API on 2026-11-23, with `claude-fable-5-2` and an API key.

Three `jp query` invocations on an unchanged first message produced no
rejection.
Adding a `cmd://date?arg=+%s` attachment on the fourth changed the first
message: one rejected request, repaired as `PrefixMismatch` with 3 blocks
stripped, and the retry carried no thinking and succeeded.
The fifth invocation took one round again, stripping the fourth's single block.

Not exercised live: a rejection that names a block with valid thinking before
it.
A change to the first message invalidates every thinking block, so nothing
earlier survived to show the kept blocks are accepted on the retry.
If the API rejects them, it names an earlier block and the next round strips
from there.
