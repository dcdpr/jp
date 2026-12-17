# Invalid-signature repair strips one turn per failed request

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-02
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=follow-up
- **Parent**: T-1xt7t6v

`anthropic/thinking_repair.rs` repairs three rejections of a replayed `thinking`
block.
A prefix mismatch (`bound to a different conversation`) is repaired in one
rejected request (T-1p4mce7).
The other two strip the thinking of one assistant turn per rejected request:

- `InvalidSignature`: the error stops after ``Invalid `signature` in `thinking`
  block``.
  Anthropic's docs give the cause as a signature that was truncated, altered, or
  sent back empty.
- `UnmodifiableTurn`: the error says `cannot be modified`.

`MAX_CONSECUTIVE_REBUILDS` ends the turn after ten rounds, so a conversation
with more than ten damaged turns aborts.
The recorded patches persist, and the next `jp query` continues the repair.

No conversation that reproduces either rejection is on hand.
Both come from a history that differs from what the API returned, which JP does
not produce on purpose.

## What is not known

Three facts decide what the repair should strip, and none has been recorded
against a model with preserved thinking.

**What a gap produces.** Anthropic requires the thinking blocks of a request to
form an unbroken run: the oldest, the newest, or all of them can be omitted, but
not one in between, and a gap invalidates the blocks after it.
Stripping one turn in the middle of a conversation leaves a gap.
If the API answers the gap with `bound to a different conversation`, the
prefix-mismatch repair strips the later blocks in one more round.
If it answers with something else, the repair may not converge.

**How the position is numbered.** These two rejections read
`messages.N.content.M` as a logical turn and a flat content index inside it,
after a recorded rejection that named `messages.9.content.88` in a request of 99
messages.
A prefix-mismatch rejection names an index into the request's messages.
Whether the two older errors still count logical turns is unverified.

Anthropic's docs add that a position counts a `role: "system"` message or a
consecutive same-role message as part of the preceding message.
JP sends neither: `convert_events` merges consecutive messages of one role.
RFD 105 adds `role: "system"` messages, and from then on a prefix-mismatch
position can be lower than the index in the request.
Anthropic's advice for that case is to strip every thinking block.

**Which turn `cannot be modified` concerns.**
`ThinkingRejection::UnmodifiableTurn` is documented as always concerning the
final assistant turn, and its fallback searches only that turn.
Anthropic's troubleshooting page says the mismatch can be in any assistant turn,
although the message says "latest".

## Work

- [ ] Record what Claude Fable 5.2 answers when one stored signature is altered,
      in the oldest, a middle, and the newest of three answers with thinking
- [ ] Record the same with a tool loop in the altered turn, where a logical turn
      and a message index differ
- [ ] Record what the API answers once the middle turn's thinking is stripped
- [ ] Choose the strip range from the recordings
- [ ] Correct the `UnmodifiableTurn` documentation and fallback if the
      recordings show an earlier turn

Two candidate ranges, both valid under the unbroken-run rule:

- The named turn and every thinking block before it.
  This keeps the newest reasoning, and costs one round per damaged turn that
  follows.
- Every thinking block.
  This converges in one round and keeps nothing.

Sources:

- https://platform.claude.com/docs/en/build-with-claude/thinking-troubleshooting
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
