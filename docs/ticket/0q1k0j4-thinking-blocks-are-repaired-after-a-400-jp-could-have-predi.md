# Thinking blocks are repaired after a 400 JP could have predicted

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-09-22
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=enhancement

Claude models with preserved thinking check every replayed `thinking` block
against the content that preceded it when it was produced: `system`, `tools`,
and every earlier message.
A request that changes any of that content fails the prefix check.
Claude Fable 5.2, Mythos 5.2, and Mythos 5.1 reject it with a 400: `Invalid
'signature' in 'thinking' block. The block is bound to a different
conversation`.
Claude Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5 either reject it the same
way or return no error, and then the model reads reasoning about content that
has since changed.

JP repairs the 400 in `anthropic/thinking_repair.rs`.
`classify_thinking_rejection` classifies the error, `build_thinking_patches`
strips the signature of the named block and of every thinking block after it,
and the stream yields a notice, the patches, and `FinishReason::Retry` so
`turn_loop` reissues the request.
One rejected request repairs the conversation.

The repair is entirely reactive.
Every prefix change costs a rejected request.
When the API returns no error instead, the repair never runs and the stale
reasoning stays in the request.

## What JP already knows

The conversation's config is an ordered series of deltas in the stream
(`jp_conversation::stream::config_delta`), so the model, the tools, and the
system prompt in force at every point are recoverable by folding forward.
When JP is about to issue a request it can compare the config that produced the
stored thinking blocks against the config it is about to send, and strip the
provider metadata itself when the two disagree in a way the API rejects.
That turns a failed request plus a repair into no failed request at all, and
covers the models that let a mismatch through without an error.

Stripping has to follow the API's rule that the thinking blocks in a request
form an unbroken run: the oldest, the newest, or all of them can be omitted, but
not one in between.
Thinking produced before the change stays valid, so the blocks to strip are the
ones after the first changed content.

Predicting the mismatch does not keep the reasoning.
The thinking after a change is lost either way; only an unchanged `system`,
`tools`, and message history keeps it.

Config does not cover attachments.
They are resolved again on every `jp query` and prepended to the first user
message, so a config comparison does not see their content change.
RFD 065 stores attachment content with the turn that attached it, which removes
that trigger.

The API can also do the stripping: with the
`thinking-binding-controls-2026-08-01` beta header,
`thinking.block_binding.prefix_mismatch_behavior = "drop_block"` drops the
failing blocks instead of rejecting the request.
Comment 1 records why that setting cannot be sent on Sonnet 5.5 with reasoning
off.

## What changes the prefix

- A `--cfg` delta applied mid-conversation that changes `system` or `tools`.
- An attachment whose content differs between two `jp query` invocations.
  This workspace's `default` persona attaches the current date, so a
  conversation continued on a later day fails the check.
- A JP upgrade that rewords a tool description or a system prompt section.
  This one has not been observed; Anthropic's docs say one changed word of a
  tool description is enough.

Thinking cannot be turned off on Opus 5.5 or Fable 5.2, but the model decides
per request whether to think, so only some responses carry a block.

## Silent drops

A block the target model or account cannot read is dropped without an error.
Changing `assistant.model.id` mid-conversation does this: Opus 5.5 blocks are
read only by Opus 5.5, Fable 5.1, and Mythos 5.1, and Fable 5.2 blocks only by
Fable 5.2 and Mythos 5.2.
So does a credential fallback to another account.
JP prints nothing in either case.

With the same beta header, each response carries an `input_transformations`
array listing the thinking blocks the API dropped or let through.
JP's Anthropic provider does not read it.
A notice built from that array is a different fix from predicting a mismatch,
and possibly a different ticket.

## Severity

Low.
The repair works and tells the user how many reasoning blocks it dropped.
The cost is one rejected request per prefix change, which is every `jp query`
for a conversation with an attachment that changes on each invocation.
On the models that may return no error, a mismatch can leave stale reasoning in
the request with no repair and no notice.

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
