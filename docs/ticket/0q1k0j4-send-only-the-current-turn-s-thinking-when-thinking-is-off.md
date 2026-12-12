# Send only the current turn's thinking when thinking is off

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-09-22
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=enhancement
- **Parent**: T-1xt7t6v

**Starts**: after T-1xtdncy.

A request with thinking off cannot carry `thinking.block_binding`: Anthropic
rejects the field with `thinking: disabled` and with `thinking: between_tools`,
on every model.
So on Claude Sonnet 5.5 with `reasoning = off` (`between_tools`) and on Claude
Haiku 5.5 with thinking disabled, the `drop_block` setting of T-1xtdncy does not
apply.
A thinking block from an earlier turn that no longer matches what precedes it is
then rejected, or reaches the model unnoticed.

## Rule

A request with thinking off sends the thinking blocks of the turn in progress,
and omits those of earlier turns.
The request then holds no earlier block that could fail the check.

- The stored conversation is unchanged.
- A later request with thinking on sends the earlier blocks again.
  The blocks produced while thinking was off then fail the check, and the API
  drops them (T-1xtdncy).
- With thinking off, the model does not read the reasoning of earlier turns.

Not run against the API yet.
Anthropic allows omitting the oldest blocks of a run; the recording has to show
that the blocks of the turn in progress are accepted when every earlier block is
omitted.

## Work

- [x] Omit earlier turns' thinking from `BetweenTools` and `Disabled` requests,
      and log the count at `debug`
- [x] Record on Sonnet 5.5: a conversation with thinking, a changed `system`,
      then `reasoning = off`, answered without a rejected request
- [x] Record the request after that with reasoning on again
- [x] Record on Sonnet 5.5: a turn whose reasoning is turned off after its first
      tool call, sent with that turn's thinking and without the earlier turns'

The repair in `anthropic/thinking_repair.rs` stays for a rejected request.

Source:
https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks

## Comments

-----

- **From**: jp
- **Date**: 2026-09-29T18:58:28Z

Claude Sonnet 5.5 joins Fable 5.1 and Opus 5.5 under the same prefix check, and
its docs settle the open question above: a replayed block the current model
can't read is **dropped silently**, not rejected.
The request succeeds and the model runs that turn without the reasoning.
Only a prefix edit (`system`, `tools`, or an earlier message) produces the 400,
and its message (`Invalid 'signature' in 'thinking' block. The block is bound to
a different conversation...`) is one `classify_thinking_rejection` already
matches as `InvalidSignature`.

Sonnet 5.5 narrows the options for fixing this:

- The documented mitigation is the `thinking-binding-controls-2026-08-01` beta
  plus `thinking.block_binding.prefix_mismatch_behavior = "drop_block"`.
  On Sonnet 5.5 that field is accepted only with `thinking: adaptive`.
  JP sends `thinking: between_tools` there when `reasoning = off`, and sending
  `block_binding` with it is a 400.
  So with reasoning off, the only fixes are an append-only history or JP
  stripping the stale blocks itself, which is the proactive approach this ticket
  proposes.
- Sonnet 5.5 blocks are also bound to the account that produced them.
  Blocks replayed through a different credential are dropped silently
  (`organization_binding_mismatch`).
  JP's credential fallback can move a conversation between accounts, so that is
  a second way reasoning gets lost without any notice.

Source: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking

-----

- **From**: jp
- **Date**: 2026-11-09T20:00:51Z

Claude Fable 5.2 (`claude-fable-5-2`) widens this.
Its prefix check applies to **every account**, not only to accounts created on
or after 2026-08-31 as on Fable 5.1.
Every mid-conversation `--cfg` change to `system` or `tools` therefore costs one
400 and one repair round trip, for every user.

Fable 5.2 thinking blocks are also read only by Fable 5.2 and Mythos 5.2.
Switching to any other model, Fable 5.1 and Opus 5.5 included, drops them
without an error.
So does a credential fallback to another account
(`organization_binding_mismatch`).
Both are lost reasoning with no notice to the user.

Source: https://platform.claude.com/docs/en/models/fable-5-2/whats-new-fable-5-2

-----

- **From**: jp
- **Date**: 2026-11-23T15:38:31Z

Confirmed against the API on 2026-11-20 and 2026-11-23, with `claude-fable-5-2`
and an API key:

- A changed attachment is enough to trigger the 400.
  Attachments are prepended to the first user message, and the error named
  `messages.0.content.2`, the `Current Date` attachment.
  Every thinking block produced after it was rejected as `bound to a different
  conversation`.
- This workspace's `default` persona attaches `cmd://date?arg=+%Y-%m-%d`.
  A conversation continued on a later day therefore changes its first message,
  which is the example Anthropic's prefix-check page uses.
- On the subscription (ACP) route the same changing attachment produced no error
  and no repair across two invocations.
  What Claude Code does with the mismatched blocks is unknown, so the model may
  lose that reasoning there without any notice.
- Thinking produced on the subscription and replayed with an API key drew no
  error on the first API-key request.
  That fits the documented silent drop for blocks from another account.

T-1p4mce7 fixes the reactive repair: a prefix mismatch costs one rejected
request and prints a notice, where it used to cost one request per
thinking-bearing turn.
The repair still drops the reasoning of every turn after the change.
Predicting the mismatch removes the rejected request; only a stable first
message, `system`, and `tools` keep the reasoning.

-----

- **From**: jp
- **Date**: 2026-11-23T23:21:22Z

Recorded against `claude-fable-5-2` on 2026-11-23, in
`test_prefix_mismatch_keeps_thinking_before_the_named_block`:

- Editing a prompt between two answers drew a 400 naming `messages.3.content.0`,
  the first thinking block after the edit.
  The position is an index into the request's `messages`.
- The retry that kept the first answer's thinking and omitted the second
  answer's was accepted.
  Thinking produced before a change stays valid.
- The error's closing sentence named the edited content, `messages.2.content.0`.
  Its wording differs from the 2026-11-20 rejection: "A message older than
  `messages.0.content.2` differs from when this block was created" then,
  "Content before this block differs from when it was created, first at
  `messages.2.content.0`" now.
  JP does not parse that sentence.
- At `medium` effort Fable 5.2 answered a simple arithmetic question with no
  thinking block.

The description is rewritten to match what is now known.
It had said a prefix change is rejected with `thinking blocks ... cannot be
modified`, that a model which cannot turn thinking off carries a block on every
assistant turn, and that the repair costs one round per turn; it also listed the
cross-model question as open, which comment 1 settled.

-----

- **From**: jp
- **Date**: 2026-12-08T11:10:56Z

Rescoped on 2026-12-08, and retitled from "Thinking blocks are repaired after a
400 JP could have predicted".

The ticket proposed predicting every mismatch from the config stream and
stripping thinking before sending.
Two decisions made that unnecessary for requests with thinking on:

- Config changes and attachments stop changing what a request already sent
  (T-1xt7t6v).
- What still fails the check is dropped by the API, with
  `prefix_mismatch_behavior = "drop_block"` (T-1xtdncy).

What is left is the request with thinking off, which cannot carry that setting.
The description now holds the rule for it.
The comments above keep the findings from the API.

-----

- **From**: jp
- **Date**: 2026-12-11T22:06:37Z

The omission is in `anthropic/thinking_off.rs` (`omit_earlier_thinking`), called
in `chat_completion_stream` beside `set_prefix_mismatch_behavior`.

Two scope decisions the description does not state:

- **Only models flagged `preserved-thinking`** (Fable 5.2, Fable 5.1, Opus 5.5,
  Sonnet 5.5, Haiku 5.5).
  Models without the flag ignore earlier turns' thinking anyway.
  Applying the omission to them would also break `test_redacted_thinking` and
  `test_multi_turn_conversation`, whose Haiku 4.5 cassettes record thinking-off
  requests that carry earlier thinking.
- **API route only.** The subscription route builds Claude Code's transcript
  from `create_request`, so the omission is not in `create_request`.
  That route is T-1va4c21.

The turn in progress starts at the last user message that is not purely tool
results, the grouping `thinking_repair` already uses.
An assistant message left empty is removed and the user messages on either side
are joined, so message positions still match the ones the API reports.

Not covered: `force_tool_retry` sets `thinking: disabled` on a request already
built and sent through `call`, so it still replays earlier thinking.
T-1zha805 reworks that path.

The two recording items are still open.

-----

- **From**: jp
- **Date**: 2026-12-12T06:48:05Z

Recorded against `claude-sonnet-5-5` on 2026-12-12:

- `test_thinking_off_after_a_system_prompt_change`: after a changed `system`,
  the request with `reasoning = off` (`between_tools`) is answered without its
  earlier turns' thinking.
  With reasoning on again, the request sends that thinking, and the API reports
  both blocks as `thinking_dropped` / `prefix_binding_mismatch`.
- `test_thinking_off_keeps_the_thinking_of_the_turn_in_progress`: a turn that
  thinks and calls a tool with reasoning on, then returns the tool result with
  reasoning off.
  That request carries the turn's thinking and omits the earlier turns'
  thinking, which was in front of it when it was produced, and the API answers.
  The request carries `thinking-binding-controls-2026-08-01` without a
  `block_binding`, and its response reports an empty `input_transformations`
  list, so no block in it failed the prefix check.
  So the API accepts a thinking block whose earlier blocks are omitted.

Two findings:

- **`between_tools` did not think.** Three `between_tools` responses in a
  two-tool-call turn reported `thinking_tokens: 0`.
  A turn started with reasoning off rarely has thinking of its own to keep.
  The recorded case is a reasoning change in the middle of a turn.
- **The omission costs one cache miss.** The tool-result request with reasoning
  off read nothing from the prompt cache (`cache_read_input_tokens: 0`,
  `cache_creation_input_tokens: 1911`), because leaving out the earlier thinking
  changes its prefix.
  A switch back to reasoning on changes it again.
