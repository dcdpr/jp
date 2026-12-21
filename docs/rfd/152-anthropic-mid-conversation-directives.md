# RFD 152: Anthropic Mid-Conversation Directives

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-08
- **Extends**: [RFD 105]
- **Summary**: The Anthropic provider appends config changes to a running
  conversation, so replayed reasoning and the prompt cache survive them.

## Summary

The Anthropic provider appends the operator directives of [RFD 105] to its
requests: system text as `role: system` messages, and tool changes as
`tool_addition` and `tool_removal` blocks, with a tool's definition in the
message that offers it.
Top-level `system` and `tools` then stay as they were on the conversation's
first request, and each request extends the one before it.
Reasoning that still fails Anthropic's check is dropped by the API, not
rejected.

## Motivation

Claude models with preserved thinking check every replayed `thinking` block
against the content that preceded it when it was produced: `system`, `tools`,
and every earlier message ([prefix checks][anthropic-prefix]).
Five models that JP supports run the check: Claude Fable 5.2, Fable 5.1, Opus
5.5, Sonnet 5.5, and Haiku 5.5.
Fable 5.2 rejects a request that fails it with a 400; the other four reject it
or pass the stale reasoning to the model.

JP builds `system` and `tools` from the final merged config, so a config change
in a running conversation changes both for every earlier block:

- `--cfg` on a query that adds or removes system prompt text
- `jp config set --conversation ...`
- `jp q --tool c` / `--no-tool c`

Each of these fails the check for every reasoning block the conversation holds,
and the API drops those blocks from every later request (T-1xtdncy).
Each also misses the prompt cache for the whole conversation.

Anthropic's fix is to build `system` and `tools` once per conversation and to
put every update in a new message at the end ([change tools or
instructions][anthropic-change]).
[RFD 105] gives the provider the changes in position; this RFD sends them that
way.
[RFD 065] does the same for attachments, which change the first user message.

## Design

### What the user sees

Nothing changes at the command line.
On a supported model, a config change in a running conversation no longer costs
the earlier reasoning or the cached conversation.

System text that a change removes stays in the request, followed by a sentence
that says it was removed.
It is billed until a compaction summarizes the conversation from its first turn
([RFD 105]), or until a new conversation.

The definition of a tool reaches Anthropic when the tool is enabled, and not
before.

### Each request extends the one before it

On a supported model, a request is the previous request of the conversation plus
new messages at the end.
This is a rule of this provider, for the models that check it.
Other providers build their request from the current state, and keep doing so.

A test helper asserts the rule: given two requests of one conversation, the
second one's `system` and `tools` equal the first one's, and its `messages`
start with the first one's.
Only `messages` may grow: a tool appended to `tools`, or a block appended to
`system`, precedes every earlier message.
Recorded tests send `thinking.block_binding.prefix_mismatch_behavior = "error"`,
so a request that breaks the rule fails the test with Anthropic's own 400.

A tool inquiry follows the rule against the turn it belongs to.
Its thread is derived from the conversation's stream ([RFD 105]), so its request
is the turn's request with the question at the end.
It reads the turn's prompt cache, and the reasoning it sends back stays valid.

### Gates

The capabilities API does not report support for system messages in `messages`.
A flag joins the model override table, and `derive_features` copies it into
`ModelDetails::features`:

- `mid_conversation_system`: Fable 5.2, Fable 5.1, Fable 5, Opus 5.5, Opus 5,
  Opus 4.8, Sonnet 5.5, and Haiku 5.5.

A model without the flag gets the current state, as today.

Each of the eight accepts a system message and a tool defined in one
(W-0syy232#system-messages-and-tool-blocks-per-model,
W-0syy232#tools-defined-in-a-message).

The override table also gives a flagged model its wording for the sentences that
remove system text (see [System text](#system-text)).

| Kind              | Model flag                | Beta header                            |
| ----------------- | ------------------------- | -------------------------------------- |
| System text       | `mid_conversation_system` | none                                   |
| Tool changes      | `mid_conversation_system` | `inline-tools-2026-09-15`              |
| Dropped reasoning | preserved thinking        | `thinking-binding-controls-2026-08-01` |

JP adds each beta header automatically to the requests that require it, just as
it does for fast mode.
A request that carries `block_binding` adds
`thinking-binding-controls-2026-08-01`, and a request built with the tool forms
below adds `inline-tools-2026-09-15`.
Neither header is in `providers.llm.anthropic.beta_headers`, which holds extra
user-configured headers, and no setting disables either header.

The model and the flag are the same on every request of a conversation, as [RFD
105] requires.

### System text

Top-level `system` holds the units of `initial.system`.
Each directive's system changes become text blocks in one `role: system`
message: first a sentence for each removed unit, then each added unit's text, in
the order the units have in the directive's state.
A change that only reorders units is not a directive ([RFD 105]) and sends
nothing: text the model has read cannot be moved.

Anthropic has no form for removing system text, so a removal is stated.
Every sentence opens with `This conversation's configuration changed:`, which
says where the change comes from, and then names the unit by its tag, else its
title, else its opening words:

| Change                                    | The sentence continues                                                                               |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| A unit with a tag is removed              | ``the `voice` section of the system prompt has been removed.``                                       |
| A unit with a title is removed            | `the "Code Style" section of the system prompt has been removed.`                                    |
| A unit with neither is removed            | `the system prompt text that begins "You are an expert code" has been removed.`                      |
| A removed unit shares its tag or title    | ``the `voice` section of the system prompt that begins "Write plainly, in short" has been removed.`` |
| A unit is replaced under its tag or title | ``the `voice` section of the system prompt is replaced by the following.``                           |
| A unit with neither is replaced           | `the system prompt text that begins "You are an expert code" is replaced by the following.`          |

- The opening words are the first 60 characters of the unit's content, truncated
  at a word boundary.
- A unit shares its tag or title when another unit in the preceding state has
  the same one.
- A unit is replaced when the directive removes it and adds a unit under the
  same tag or title.
  A unit with neither is replaced when the directive removes one such unit and
  adds one.
- A replacing sentence is followed by the new text, as the next block of the
  message.
- A sentence is built from its directive and the preceding state, as [RFD 105]
  requires of everything a provider appends.
  A section that reuses the tag later leaves the sentence as it was sent.

`assistant.system_prompt` is one unit without a tag or title, so any edit to it
is such a replacement: the sentence, then the whole new prompt.
That includes a config file that appends to the prompt ([RFD 105]).
The old prompt is then the start of the new one, so a model that keeps following
it follows nothing that was removed, and the cost is the prompt's tokens a
second time.

#### A wording per model

Models differ in how reliably they act on a sentence that removes text, and in
which wording they act on (W-0syy232#removal-sentences).
The model override table gives each flagged model one of two wordings, next to
the flag:

| Wording | A removed unit                                                                             | Models                                                                    |
| ------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------- |
| Stated  | The sentences above                                                                        | Fable 5.2, Fable 5.1, Opus 5.5, Sonnet 5.5, and every other flagged model |
| Emptied | A unit with a tag is replaced by an empty section; any other unit uses the sentences above | Haiku 5.5                                                                 |

The emptied wording sends ``The `voice` section of the system prompt is replaced
by the following.``, without the opening, and then `<voice></voice>`.

Each of the five models with preserved thinking has the wording it acted on in
every run so far.
The opening ran on the removal of a tagged section; the other forms of the
sentence ran without it.

- A sentence uses the wording of the model that answers the turn it is placed
  in.
- It stays as it was sent when the conversation later moves to another model.
  Rewording it would change an earlier message.
- The wordings are fixed text in JP for now, and not configuration.

JP does not rebuild `system` to remove text, which would drop the reasoning
produced before the removal.
A model without the flag gets the current state, as it does for every other
change.

These sentences are part of every later request.
Rewording one in a JP release changes an earlier message of running
conversations once.

### Tools

Top-level `tools` holds the tools of `initial.tools`, with the definitions they
have there, and never changes.
Every later change is a block in the directive's system message:

| Change                               | Block                                              |
| ------------------------------------ | -------------------------------------------------- |
| A tool is offered for the first time | `tool_addition` that carries the tool's definition |
| A tool is offered again, unchanged   | `tool_addition` that names the tool                |
| A tool is withdrawn                  | `tool_removal` that names the tool                 |
| A tool's definition changes          | `tool_addition` that carries the new definition    |

- The blocks share the system message with any text of the same directive.
- A changed definition replaces the earlier one from its position on.
  That holds for a tool that sits in `tools` as well.
- A tool is named when it is offered again with the definition it was last sent
  with, which the states before the directive show.
  Anthropic documents naming a tool that `tools` declares, and accepts it for a
  tool that was defined in a message (W-0syy232#tools-defined-in-a-message).
- A tool whose definition changed while it was withdrawn sends the new
  definition.
- A conversation that starts without a tool sends no `tools`.
  Its first tool arrives in a message like any other.

Two things follow from sending a definition only where its tool is offered:

- Anthropic receives the definition of a tool only once the tool is enabled.
- A changed definition is appended, where a changed entry of `tools` would
  precede every message.

A definition in a message is part of what later reasoning is checked against.
JP resolves it again for that position on every request ([RFD 105]), so it stays
the same for as long as its source does: always for a local tool, until a JP
release for a built-in tool, and until its server changes it for an MCP tool.

W-0syy232 records the requests that tested these forms: the blocks
(W-0syy232#tools-defined-in-a-message, W-0syy232#tool-changes-by-reference), the
prompt cache (W-0syy232#the-prompt-cache), and a whole conversation on the five
models with preserved thinking (W-0syy232#the-whole-request).

### Placement

A system message with content must directly follow a user message, including one
that carries tool results, and must end `messages` or directly precede an
assistant message.

The provider places each directive's message directly after the user message
that the first response after the directive's anchor answers:

| The anchor follows                                      | The message goes after |
| ------------------------------------------------------- | ---------------------- |
| An assistant message                                    | The next user message  |
| A user message, including one that carries tool results | That user message      |

The first row is a change made with a new chat request.
The second is a change a tool makes inside a turn ([RFD 078]): it is recorded
after the tool results, and the next response of that turn has to see it.

Directives that land on the same user message share one system message, in
order.
A directive anchored before the first user message is part of `initial`, and so
is the one that directly follows a summary opening the conversation ([RFD 105]).

Placement is computed on the messages as they are sent, after empty events are
omitted and messages of one role are merged.
A user message that is not sent cannot carry a system message after it.

The position depends only on the events up to that user message, so a message
lands in the same place on every later request.

A change made with a new chat request puts its system message at the end of that
request, directly after the user's message.
The next request reads that request back from the prompt cache, on the API and
on the subscription route, one token short when the reply starts with text
(W-0syy232#a-system-message-that-ends-a-request,
W-0syy232#the-subscription-route).
Subscription-route runs in November 2026 did not (T-1s7kt7k); if that returns,
it costs the messages of one turn once.

### Reasoning that no longer matches

Some changes still alter an earlier part of the request (see the table below).
On every request with adaptive thinking to a model with preserved thinking, JP
sends `thinking.block_binding.prefix_mismatch_behavior = "drop_block"`.
The API then omits the blocks that fail its check from that request and answers.
The stored conversation keeps them.

The response lists each dropped block in `input_transformations`.
JP logs every entry with its reason and position, and prints nothing: a dropped
block follows from something the user did.

A request with thinking off cannot carry the setting.
Such a request sends only the thinking of the turn in progress, so it holds no
earlier block that could fail (T-0q1k0j4).

The repair for a rejected request stays for the cases that remain: thinking off
inside a turn, and a model not flagged in the override table.
It does not change for system messages.
The repair reads the position in Anthropic's error as an index into the
request's messages, and omits the thinking block it names and every later one.

Anthropic documents that the position counts a system message as part of the
message before it, so it can be lower than the block's index.
The repair then omits more reasoning than it has to, or all of it when the
position names no thinking block, and never less.
The one rejection observed behind system messages named the block's own index
(W-0syy232#the-position-in-a-rejection), and a recorded test pins that.

### Text JP adds for one request

Two kinds of request carry text that is not derived from the stream, so later
requests do not carry it:

- **A forced tool call** (`assistant.tool_choice` names a tool) on a model that
  rejects a forced `tool_choice` while thinking.
  JP adds an instruction to call the tool, and a retry prompt when the model
  does not call it.
  `jp q -u` is meant to force a tool the same way and does not reach the
  provider today (T-1z1pqeb).
- **A continued response**, after a stream error or an interrupt that left text.
  JP sends the partial response without its thinking, followed by a `Continue`
  user message.
  A response that left only thinking starts over instead (see [A response that
  starts over](#a-response-that-starts-over)).

Reasoning produced by such a request follows text the next request lacks, so it
fails the check from then on.
Two rules keep that from costing more than the one response:

- **The forced-tool instruction is the last message of the request.** On a model
  with `mid_conversation_system`, JP sends it as a `role: system` message at the
  end of `messages`.
  In top-level `system`, where it is today, it changes what every earlier block
  is checked against, for that one request.
  A forced tool that no state offers (a disabled tool, [RFD 105]) is defined in
  a `tool_addition` block of that message, so top-level `tools` stays as it is.
  That form has not been sent to the API.
- **Reasoning produced by such a request is recorded without its signature**,
  and so is the reasoning of a forced-tool retry.
  JP omits unsigned reasoning from every request, so that reasoning is shown and
  stored, and not sent back.

This gives up one piece of reasoning per case:

- After a forced tool call, the request that returns the tool result is sent
  without the reasoning that led to the call.
  Anthropic may answer such a request without thinking.
- After a continued response, the reasoning the model did when asked to continue
  is not sent back.
  The reasoning the interrupted response completed before it was interrupted
  keeps its signature.

W-0syy232#text-sent-with-one-request-only records the requests that tested both
rules.

### A response that starts over

A stream can fail after a `thinking` block is complete and before the response
stores anything else, for example while tool call arguments are streaming.
The conversation then ends with an assistant message that holds only that
thinking.
Anthropic rejects thinking in a message that is being continued, so JP omits the
message, and the retry sends the same input as the request that failed.
No text is added, and the response starts over.

The new response is produced without the thinking of the failed attempt.
A later request that sends both attempts places the new thinking after a block
that did not precede it, so that thinking fails the check from then on.

When the new response produces its first content, JP removes the signature from
the thinking of the failed attempt, with a patch overlay as the repair for a
rejected request does.
Later requests then send only the new response, which is what they would have
sent had the first attempt never happened.
The reasoning of the failed attempt is still stored and shown.
A retry that fails before it produces content leaves the signature in place.

W-0syy232#a-response-that-starts-over records the requests that tested this
(T-23tak9m).
The subscription route applies neither this rule nor the one for a continued
response (T-250xxaf).

### What still changes an earlier part of the request

| Change                                                              | Effect on Fable 5.2                                           |
| ------------------------------------------------------------------- | ------------------------------------------------------------- |
| A compaction ([RFD 064]) that summarizes or strips turns        | Reasoning of the turns after it is dropped                    |
| A model switch, or a credential fallback to another account         | Reasoning the new model cannot read is dropped                |
| A JP release that rewords a built-in tool or a removal sentence     | Reasoning after the place it was sent is dropped once         |
| An MCP server that changes the definition of a tool already offered | Reasoning after the place it was sent is dropped once         |
| An MCP server JP no longer starts, once its last tool is disabled   | Reasoning after the place its tools were sent is dropped once |
| The first request after this RFD lands, in an existing conversation | Earlier reasoning is dropped once                             |
| The first tool of a conversation that started without one           | None on reasoning: the prompt cache is rebuilt once           |
| A reasoning effort change                                           | None: `effort` is outside the check                           |

Each conversation keeps working.

A summary that opens the conversation also brings top-level `system` and `tools`
up to the state at the end of the turns it covers ([RFD 105]).
That is where removed system text is dropped from the request.

## Drawbacks

**Context grows.** Removed text stays in the request, and a config file applied,
replaced, and applied again sends its text twice.
A compaction that only strips reasoning or tool calls leaves that text in place.

**A removal is advice.** The model still reads the removed text and a sentence
that asks it to disregard it, and a model can decide not to.
The wording per model lowers that risk and does not end it.
A tool removal is the exception: `tool_removal` withdraws the tool.

**JP's wording becomes history.** The removal sentences and every tool
description are part of what later reasoning is checked against.

**Tool changes depend on a beta.** If its shape changes, requests that carry
tool forms fail until JP is updated.

**The beta headers cannot be switched off.** A gateway behind `base_url` that
rejects a beta header fails every request that carries it.
The same holds for every other protocol field JP sends.

**A definition is sent again when it changes.** That costs the definition's
tokens at that position.

**Each model's removal wording is found by testing it.** A conversation keeps
the wording of every sentence it holds.

**`drop_block` hides a change JP keeps making.** Anthropic advises against
leaving it on for that reason.
The test helper and `"error"` in recorded tests are what catches such a change.

## Alternatives

**Rewrite `system` when text is removed.** The request then matches the config
exactly, on every model.
Rejected: it is what Anthropic advises against, and the reasoning produced
before the removal is lost for the rest of the conversation.
Applying a config file with another role halfway through a conversation would
discard the reasoning built up before it.

**One removal wording for every model.** Rejected: of the five wordings tried,
none held on all five models with preserved thinking.

**A wording that every model of the conversation acts on.** For a conversation
that has used two models, choose a wording both act on.
Rejected for now: a sentence that was sent keeps its wording, the models that
read a new sentence later are not known when it is written, and it needs a
tested wording for each pair of models.
The model that answers the turn is the one reader that is known.

**A setting that chooses between appending and rewriting.** Rejected for now:
the choice has to hold for every later request of a conversation, and one
behavior is simpler to reason about.
A summary that opens the conversation already rebuilds `system` and `tools`
([RFD 105]), at a point where the earlier reasoning is dropped anyway.

**Reject and repair on every model** (`prefix_mismatch_behavior = "error"`).
Rejected: each change costs a rejected request, and the repair removes the
reasoning from the conversation, where `drop_block` leaves it in place for a
request that matches again.

**Store each request as it was sent.** Anthropic's own advice.
Rejected: it puts one provider's wire format in the conversation.
The config deltas, the recorded attachments, and the events are enough to build
the same request again.

**Requiring users to opt in through `beta_headers`.** Rejected: the fix would be
off until each user finds the headers.

**Including the headers in the default `beta_headers`.** Rejected: a configured
list replaces a default, and a conversation stores its list, so the fix would be
off for every user with a header of their own and for every existing
conversation.
Preserving the default beneath a user-configured list would make `beta_headers`
the only list field whose default survives being overridden.

**A setting to disable the headers.** Rejected for now: no other protocol field
JP sends has a toggle.

**Record the forced tool on the `ChatRequest`.** Every later request then
repeats the instruction.
Rejected: the instruction is meant for one request, and the model would read it
for the rest of the conversation.

**Record where a response was continued.** Every later request then repeats the
`Continue` message, which keeps the continuation's reasoning.
Rejected: later requests would also have to omit the reasoning the interrupted
response completed, as the continuation request does, so the marker trades one
block for another.

**Record the reasoning of a restarted response without its signature**, as for a
continued response.
Rejected: later requests would send the reasoning of the failed attempt in place
of the reasoning behind the answer, directly before a tool call or text it did
not produce.
Whether the API accepts that block is unknown.

**Declare every configured tool in `tools`, the disabled ones with
`defer_loading`.** Anthropic's advice for tools known at the first request: a
`tool_addition` block then offers a tool by naming it.
Rejected for four reasons:

- It sends Anthropic the definition of a tool the user disabled.
- A definition that changes still changes `tools`, which drops all earlier
  reasoning.
- A conversation's first deferred tool rebuilds its prompt cache, unless every
  conversation declares a placeholder tool that is never offered
  (W-0syy232#a-conversation-s-first-deferred-tool).
- Anthropic rejects a `tools` list in which every tool is deferred, so a
  conversation that starts without a tool cannot use it.

**Turn-scoped system messages (`clear_at`).** A message that the model stops
reading after the next user message.
Config changes persist, so they have no use for it.

## Non-Goals

- **Reasoning effort.** It stays a top-level value, and a change costs the cache
  and no reasoning.
  Appending it is future work, for the models that cannot turn thinking off.
- **Recording an MCP tool's definition.** JP reads it from the server on every
  request, so a server that changes it changes what an earlier request sent
  (T-256gv0n).
- **The subscription route.** Claude Code builds that request, and JP keeps
  sending it the current state.
  System text can be appended there through a record in the transcript JP writes
  (T-1va4c21); tool changes cannot, because Claude Code rebuilds `tools` from
  what JP's MCP server lists (T-26e7tdz).
- **Bedrock and Vertex.** JP talks to the Claude API.
- **A note that withdraws a removal.** Text removed and applied again is sent
  again in full.
- **OpenAI.** It has its own forms and its own RFD.
- **The Claude Mythos models.** JP does not test or support them.

## Risks and Open Questions

### A removal sentence can be ignored

A model can keep following system text after the sentence that says it was
removed.
In the runs where one did, it took the system message for part of the user's
turn, and a user cannot change the system prompt
(W-0syy232#why-a-model-keeps-following-removed-text).
An instruction to a model is best effort, and so is its removal.

Each model's wording rests on few runs: four per wording and model, on the
removal of a tagged section.
Claude Fable 5, Opus 5, and Opus 4.8 have run none.
A report of a removal that did not take effect is the reason to make the
wordings configurable, so that JP does not have to find a new wording for each
model.

### The design was probed with single runs

W-0syy232 records what was sent to the API to test this design.
Most results are one run against Claude Fable 5.2.
The recorded tests of phases 3 to 5 repeat them.

### A system message after a tool result

Claude Sonnet 5.5 and Haiku 5.5 can treat a system message placed right after a
tool result as untrusted text and ignore it.
Config deltas are recorded before a turn's chat request today, so a directive
follows the user's own message.
A config change a tool makes inside a turn ([RFD 078]) lands after a tool
result.
No request with a system message in that position has been sent to the API.

### A directive after an assistant message that ends the request

A directive whose anchor follows an assistant message needs a later user
message.
A request ends with an assistant message only when it continues a response that
was cut short, and JP records no config change between a response and its
continuation, so no request ends on such a directive.

## Implementation Plan

Five parts of this design are on `main` ahead of the phases:

- `drop_block`, its beta header, and the logging of `input_transformations`
  (T-1xtdncy)
- The rule for a request with thinking off (T-0q1k0j4)
- The rule for a continued response (T-1zha804)
- The rule for a response that starts over (T-23tak9m)
- The test helper (T-1zgv8kt)

**Phase 1: Fork support.** In the `async-anthropic` fork: `MessageRole::System`;
`tool_addition` blocks that carry a definition or name a tool; `tool_removal`
blocks that name a tool.
Independently mergeable.

**Phase 2: Gates.** The `mid_conversation_system` flag on the eight models.
T-1xtdncy adds `thinking-binding-controls-2026-08-01` to the requests that carry
`block_binding`.
Independently mergeable.

**Phase 3: System text.** Top-level `system` from `initial`, the system
messages, the removal sentences with each model's wording, and placement on the
messages as sent.
A recorded rejection in a request that holds system messages pins how the repair
reads its position.
Tests pin that a section reusing a tag later leaves an earlier removal sentence
as it was sent, and that a change of order sends nothing.
Done when the scenario of `test_prefix_mismatch_after_a_system_prompt_change`,
with the change made through a config delta, extends its first request and keeps
both answers' thinking.
Depends on [RFD 105] phase 1 and phases 1 and 2.

**Phase 4: Tools.** Top-level `tools` from `initial`, the tool blocks, and the
`inline-tools-2026-09-15` header on the requests that carry one.
Recorded tests cover a tool that is offered, withdrawn, and offered again, a
definition that changes, and a conversation that starts without a tool.
Done when the scenario of `test_prefix_mismatch_after_a_tool_is_added`, with the
tool enabled through a config delta, extends its first request and keeps both
answers' thinking.
Depends on [RFD 105] phase 2 and phase 3.

**Phase 5: Forced tool calls.** The instruction as the last system message on a
model with the flag, and the reasoning of the answer and of its retries recorded
without a signature.
Depends on phases 1 and 2.

## References

- [Prefix checks on thinking blocks][anthropic-prefix]
- [Change tools or instructions without failing the prefix
  check][anthropic-change]
- [Mid-conversation system messages and tool changes][anthropic-midconv]
- [Fix a thinking block bound to a different conversation][anthropic-fix]:
  `drop_block`, `input_transformations`, and how positions are counted
- [RFD 064]: the compaction that summarizes or strips turns
- [RFD 065]: attachments recorded on the turn that attached them
- [RFD 078]: tool config mutation, a source of config changes inside a turn
- [RFD 105]: operator directives and the provider boundary
- W-0syy232: the requests sent to the API to test this design, and their results

[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 105]: 105-mid-conversation-operator-directives.md
[anthropic-change]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
[anthropic-fix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
[anthropic-midconv]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
[anthropic-prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
