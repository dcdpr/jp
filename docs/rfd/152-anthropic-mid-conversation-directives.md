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
`tool_addition` and `tool_removal` blocks, with each tool definition sent in the
message that offers the tool.
Top-level `system` and `tools` remain fixed after the first request, so each
subsequent request extends the previous one.
Any reasoning block that still fails Anthropic's prefix check is dropped by the
API instead of triggering a rejection.

## Motivation

Claude models with preserved thinking check every replayed `thinking` block
against the content that preceded it when it was produced: `system`, `tools`,
and every earlier message ([prefix checks][anthropic-prefix]).
Five models that JP supports run the check: Claude Fable 5.2, Fable 5.1, Opus
5.5, Sonnet 5.5, and Haiku 5.5.
Fable 5.2 rejects a failing request with HTTP 400; the other four either reject
it or pass stale reasoning to the model.

JP builds `system` and `tools` from the final merged config, so a config change
in a running conversation changes both for every earlier block:

- `--cfg` on a query that adds or removes system prompt text
- `jp config set --conversation ...`
- `jp q --tool c` / `--no-tool c`

Each of these invalidates every earlier reasoning block in the conversation,
causing the API to drop those blocks from subsequent requests (T-1xtdncy).
Each also misses the prompt cache for the whole conversation.

Anthropic's fix is to build `system` and `tools` once per conversation and put
every update in a new message at the end ([change tools or
instructions][anthropic-change]).
[RFD 105] supplies those changes anchored at their stream positions, and the
Anthropic provider appends them in place.
[RFD 065] does the same for attachments, which otherwise change the first user
message.

## Design

### What the user sees

Nothing changes at the command line.
On a supported model, mid-conversation config changes preserve both earlier
reasoning and the prompt cache.

Removed system text stays in the request, followed by a notice stating that it
was removed.
It is billed until a compaction summarizes the conversation from its first turn
([RFD 105]), or until a new conversation starts.

A tool definition is sent to Anthropic only when the tool is enabled.

### Each request extends the one before it

On a supported model, each request equals the previous request in the
conversation plus new messages at the end.
This rule applies to the Anthropic provider on models that run prefix checks.
Other providers continue building each request from the current state.

A test helper asserts this invariant: given two consecutive requests in a
conversation, both have identical `system` and `tools` fields, and the second
request's `messages` begin with the first request's `messages`.
Only `messages` may grow, because appending to `tools` or `system` modifies
content that precedes every earlier message.
Recorded tests send `thinking.block_binding.prefix_mismatch_behavior = "error"`,
so a request that breaks the invariant fails the test with Anthropic's HTTP 400.

A tool inquiry follows the same rule against the turn it belongs to.
Its thread is derived from the conversation stream ([RFD 105]), so its request
extends the turn request with the inquiry prompt at the end.
It reads the turn's prompt cache, and its replayed reasoning stays valid.

### Gates

The capabilities API does not report support for system messages in `messages`.
A flag joins the model override table, and `derive_features` copies it into
`ModelDetails::features`:

- `mid_conversation_system`: Fable 5.2, Fable 5.1, Fable 5, Opus 5.5, Opus 5,
  Opus 4.8, Sonnet 5.5, and Haiku 5.5.

A model without the flag receives the final resolved state at the top level of
the request.

All eight models accept `role: system` messages and inline tool definitions
(W-0syy232#system-messages-and-tool-blocks-per-model,
W-0syy232#tools-defined-in-a-message).

The override table also selects each flagged model's removal wording (see
[System text](#system-text)).

| Kind              | Model flag                | Beta header                            |
| ----------------- | ------------------------- | -------------------------------------- |
| System text       | `mid_conversation_system` | none                                   |
| Tool changes      | `mid_conversation_system` | `inline-tools-2026-09-15`              |
| Dropped reasoning | preserved thinking        | `thinking-binding-controls-2026-08-01` |

JP adds each beta header automatically to the requests that require it, just as
it does for fast mode.
A request carrying `block_binding` adds `thinking-binding-controls-2026-08-01`,
and a request carrying inline tool blocks adds `inline-tools-2026-09-15`.
Neither header is in `providers.llm.anthropic.beta_headers`, which holds extra
user-configured headers, and no setting disables either header.

The delivery mode is evaluated from stable inputs (the model and its capability
flag) on every request, as [RFD 105] requires.

### System text

Top-level `system` holds the units of `initial.system`.
System changes from a directive become text blocks in one `role: system`
message: first a removal notice for each removed unit, then the text of each
added unit in the order it appears in `directive.state`.
A change that only reorders units is not a directive ([RFD 105]) and sends
nothing, because text the model has already read cannot be moved.

Anthropic has no native wire format for removing system text, so removals are
stated as text.
Every removal notice opens with `This conversation's configuration changed:` to
identify the source of the change, then identifies the unit by tag, title, or
opening text:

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
  the same tag or title.
- A unit is treated as replaced when the directive removes it and adds a unit
  with the same tag or title, or when the directive removes one untagged,
  untitled unit and adds one.
- A replacement notice is followed by the new text as the next block of the
  message.
- Each notice is built from its directive and the preceding state, as [RFD 105]
  requires of everything a provider appends.
  A later section that reuses the same tag leaves the earlier notice unchanged.

`assistant.system_prompt` is one unit without a tag or title, so any edit to it
produces a replacement notice followed by the full new prompt.
That includes a config file that appends to the prompt ([RFD 105]).
Because the old prompt is a prefix of the new one, a model that continues
following the old text does not follow removed instructions; the only cost is
sending the prompt tokens a second time.

#### A wording per model

Models differ in how reliably they act on a removal notice, and in which wording
they follow (W-0syy232#removal-sentences).
The model override table assigns each flagged model one of two wordings next to
the flag:

| Wording | A removed unit                                                                             | Models                                                                    |
| ------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------- |
| Stated  | The sentences above                                                                        | Fable 5.2, Fable 5.1, Opus 5.5, Sonnet 5.5, and every other flagged model |
| Emptied | A unit with a tag is replaced by an empty section; any other unit uses the sentences above | Haiku 5.5                                                                 |

The emptied wording sends ``The `voice` section of the system prompt is replaced
by the following.`` (without the opening prefix), followed by `<voice></voice>`.

Each of the five models with preserved thinking uses the wording it followed in
every probe run.
The `This conversation's configuration changed:` prefix was tested on
tagged-section removals; the other sentence forms were tested without it.

- A notice uses the wording of the model answering the turn where it is placed.
- It stays as sent if the conversation later switches to another model, because
  rewording it would modify an earlier message.
- The removal wordings are hardcoded in JP rather than user-configurable.

JP does not rebuild `system` to remove text, which would drop the reasoning
produced before the removal.
A model without the flag receives the final resolved state, as it does for every
other change.

These notices become part of every subsequent request.
Rewording one in a JP release changes an earlier message of running
conversations once.

### Tools

Top-level `tools` holds the definitions from `initial.tools` and never changes.
Every subsequent change is a block in the directive's system message:

| Change                               | Block                                              |
| ------------------------------------ | -------------------------------------------------- |
| A tool is offered for the first time | `tool_addition` that carries the tool's definition |
| A tool is offered again, unchanged   | `tool_addition` that names the tool                |
| A tool is withdrawn                  | `tool_removal` that names the tool                 |
| A tool's definition changes          | `tool_addition` that carries the new definition    |

- The blocks share the system message with any system text from the same
  directive.
- A changed definition replaces the earlier one from its position onward.
  That holds for a tool declared in top-level `tools` as well.
- A tool re-offered with the same definition it was last sent with is referenced
  by name, determined from the states preceding the directive.
  Anthropic documents referencing a tool declared in `tools` by name, and also
  accepts it for a tool defined inline in a message
  (W-0syy232#tools-defined-in-a-message).
- A tool whose definition changed while it was withdrawn sends the new
  definition.
- A conversation that starts without tools omits top-level `tools`, and its
  first tool is sent in a `tool_addition` block like any later tool.

Two things follow from sending a definition only where its tool is offered:

- Anthropic receives a tool definition only once the tool is enabled.
- A changed definition is appended in `messages` instead of modifying top-level
  `tools`, which precedes every message.

A definition in a message is part of what later reasoning is checked against.
JP resolves it again for that position on every request ([RFD 105]), so it stays
unchanged as long as its source does: always for a local tool, until a JP
release changes it for a built-in tool, and until its server changes it for an
MCP tool.

W-0syy232 records the requests that tested these forms: the blocks
(W-0syy232#tools-defined-in-a-message, W-0syy232#tool-changes-by-reference), the
prompt cache (W-0syy232#the-prompt-cache), and a complete conversation on the
five models with preserved thinking (W-0syy232#the-whole-request).

### Placement

A system message with content must directly follow a user message (including one
carrying tool results), and must either end `messages` or directly precede an
assistant message.

The provider places the system message for each directive directly after the
user message that precedes the first response following the anchor:

| The anchor follows                                      | The message goes after |
| ------------------------------------------------------- | ---------------------- |
| An assistant message                                    | The next user message  |
| A user message, including one that carries tool results | That user message      |

The first row is a change made with a new chat request.
The second is a mid-turn config change made by a tool ([RFD 078]), which is
recorded after the tool results so the next response in that turn sees it.

Directives landing on the same user message share one system message, in order.
A directive anchored before the first user message is part of `initial`, as is
the directive directly following a leading summary ([RFD 105]).

Placement is computed on the rendered messages, after empty events are omitted
and adjacent messages with the same role are merged.
A user message that is not sent cannot carry a system message after it.

The position depends only on the events up to that user message, so a system
message lands in the same place on every subsequent request.

A change made with a new chat request places its system message at the end of
that request, directly after the user message.
The next request reads that request back from the prompt cache on both the API
and the subscription route, one token short when the reply starts with text
(W-0syy232#a-system-message-that-ends-a-request,
W-0syy232#the-subscription-route).
Subscription-route runs in November 2026 missed the cache in this shape
(T-1s7kt7k); if that regression returns, it invalidates only one turn's messages
once.

### Reasoning that no longer matches

Some changes still alter an earlier part of the request (see the table below).
On every request with adaptive thinking to a model with preserved thinking, JP
sends `thinking.block_binding.prefix_mismatch_behavior = "drop_block"`.
The API then omits any blocks failing its prefix check from that request and
answers normally.
The stored conversation keeps them.

The response lists each dropped block in `input_transformations`.
JP logs each entry with its reason and position without printing to the
terminal, because dropped blocks are an expected consequence of user actions.

A request with thinking off cannot carry `block_binding`.
Such a request sends only the thinking of the turn in progress, so it holds no
earlier block that could fail (T-0q1k0j4).

The repair for a rejected request stays for the remaining cases: thinking off
inside a turn, and models not flagged in the override table.
It does not change for system messages.
The repair reads the position in Anthropic's error as an index into `messages`
and omits the named thinking block and every later one.

Anthropic documents that the error position counts a system message as part of
the message before it, so it can be lower than the block's index.
The repair then omits more reasoning than necessary (or all of it if the
position names no thinking block), and never less.
The rejections observed after system messages named the block's own index
(W-0syy232#the-position-in-a-rejection), which a recorded test pins.

### Text JP adds for one request

Two kinds of requests carry transient text that is not derived from the stream,
so later requests omit it:

- **A forced tool call** (`assistant.tool_choice` names a tool) on a model that
  rejects a forced `tool_choice` while thinking.
  JP adds an instruction to call the tool, and a retry prompt if the model does
  not call it.
  `jp q -u` is intended to force a tool the same way, though it does not reach
  the provider yet (T-1z1pqeb).
- **A continued response**, after a stream error or an interrupt that left text.
  JP sends the partial response without its thinking, followed by a `Continue`
  user message.
  A response that left only thinking starts over instead (see [A response that
  starts over](#a-response-that-starts-over)).

Reasoning produced by such a request follows text the next request omits, so it
fails the prefix check from then on.
Two rules limit that loss to the single response:

- **Send the forced-tool instruction as the last message.** On a model with
  `mid_conversation_system`, JP sends it as a `role: system` message at the end
  of `messages`.
  Placing it in top-level `system` instead would invalidate every earlier
  thinking block for that request.
  A forced tool that no state offers (a disabled tool, [RFD 105]) is defined in
  a `tool_addition` block of that message, leaving top-level `tools` unchanged.
  This inline form for a disabled forced tool has not yet been tested against
  the API.
- **Record the response's reasoning without its signature**, along with the
  reasoning of any forced-tool retry.
  JP omits unsigned reasoning from every request, so that reasoning is shown and
  stored without being replayed.

This gives up one piece of reasoning per case:

- After a forced tool call, the request returning the tool result is sent
  without the reasoning that led to the call.
  Anthropic may answer such a request without thinking.
- After a continued response, the reasoning produced when continuing is not
  replayed.
  The reasoning completed before the interruption keeps its signature.

W-0syy232#text-sent-with-one-request-only records the requests that tested both
rules.

### A response that starts over

A stream can fail after a `thinking` block completes and before the response
stores anything else, for example while tool call arguments are streaming.
The conversation then ends with an assistant message holding only that thinking.
Anthropic rejects thinking in a message being continued, so JP omits the
message, and the retry sends the same input as the failed request.
No text is added, and the response starts over.

The new response is produced without the thinking of the failed attempt.
A later request sending both attempts places the new thinking after a block that
did not precede it, so that thinking fails the prefix check from then on.

When the new response produces its first content, JP removes the signature from
the failed attempt's thinking using a patch overlay, matching the repair for a
rejected request.
Later requests then send only the new response, as if the first attempt never
happened.
The failed attempt's reasoning remains stored and visible.
A retry that fails before producing content leaves the signature in place.

W-0syy232#a-response-that-starts-over records the requests that tested this
(T-23tak9m).
The subscription route applies neither this rule nor the rule for a continued
response (T-250xxaf).

### What still changes an earlier part of the request

| Change                                                              | Effect on Fable 5.2                                           |
| ------------------------------------------------------------------- | ------------------------------------------------------------- |
| A compaction ([RFD 064]) that summarizes or strips turns        | Reasoning of the turns after it is dropped                    |
| A model switch, or a credential fallback to another account         | Reasoning the new model cannot read is dropped                |
| A JP release that rewords a built-in tool or a removal notice       | Reasoning after the place it was sent is dropped once         |
| An MCP server that changes the definition of a tool already offered | Reasoning after the place it was sent is dropped once         |
| An MCP server JP no longer starts, once its last tool is disabled   | Reasoning after the place its tools were sent is dropped once |
| The first request after this RFD lands, in an existing conversation | Earlier reasoning is dropped once                             |
| The first tool of a conversation that started without one           | Reasoning preserved; prompt cache rebuilt once                |
| A reasoning effort change                                           | None (`effort` is outside the prefix check)                   |

Each conversation keeps working.

A leading summary also brings top-level `system` and `tools` up to the state at
the end of the turns it covers ([RFD 105]).
That is where removed system text is dropped from the request.

## Drawbacks

- **Context grows.** Removed text stays in the request, and a config file
  applied, replaced, and applied again sends its text twice.
  A compaction that only strips reasoning or tool calls leaves that text in
  place.
- **A removal is advice.** The model still reads the removed text and a notice
  asking it to disregard it, and can ignore the notice.
  Per-model wording lowers that risk without eliminating it.
  Tool removal is the exception: `tool_removal` withdraws the tool natively.
- **JP's wording becomes history.** Removal notices and tool descriptions are
  part of what later reasoning is checked against.
- **Tool changes depend on a beta.** If the beta's wire format changes, requests
  carrying tool blocks fail until JP is updated.
- **The beta headers cannot be disabled.** A gateway behind `base_url` that
  rejects a beta header fails every request carrying it, as with any other
  protocol field JP sends.
- **A changed definition is sent again.** That spends the definition tokens
  again at that position.
- **Each model's removal wording is empirical.** Each wording is chosen by
  probing the model, and every conversation retains the wording of the notices
  it holds.
- **`drop_block` hides prefix regressions.** Anthropic advises against leaving
  it enabled for that reason.
  The request-extension test helper and `"error"` in recorded tests catch
  regressions instead.

## Alternatives

### Rewrite `system` when text is removed

Rewriting `system` keeps the request aligned with the config on every model.
Rejected because Anthropic advises against it, and the reasoning produced before
the removal is lost for the rest of the conversation.
Applying a config file with another role mid-conversation would discard all
earlier reasoning.

### One removal wording for every model

Using a single removal wording across all models was rejected because none of
the five tested wordings held on all five models with preserved thinking.

### A wording that every model in the conversation follows

Choosing a wording that works across all models used in a conversation is
deferred: an already-sent notice keeps its wording, future model switches are
unknown when the notice is written, and it requires a tested wording for every
pair of models.
The model answering the turn is the one reader known at write time.

### A setting that chooses between appending and rewriting

Adding a config toggle between appending and rewriting is deferred because the
choice must hold for every later request in a conversation, and a single
behavior is simpler to reason about.
A leading summary already rebuilds `system` and `tools` ([RFD 105]) at a point
where earlier reasoning is dropped anyway.

### Reject and repair on every model

Using `prefix_mismatch_behavior = "error"` in production was rejected because
each change costs a rejected request, and the repair removes reasoning from the
conversation, whereas `drop_block` leaves it intact for requests that match
again.

### Store each request as it was sent

Anthropic recommends this approach.
Rejected because it stores provider-specific wire format in the conversation.
Config deltas, recorded attachments, and stream events are enough to rebuild the
same request.

### Require users to opt in through `beta_headers`

Requiring users to add the beta headers in `beta_headers` was rejected because
the fix would stay off until each user configured them.

### Include the headers in the default `beta_headers`

Adding the headers to the default `beta_headers` list was rejected because a
user-configured list replaces the default, and a conversation stores its list,
so the fix would stay off for users with custom headers and for existing
conversations.
Preserving the default beneath a user-configured list would make `beta_headers`
the only list field whose default survives an override.

### A setting to disable the headers

Adding a setting to disable these headers is deferred because no other protocol
field JP sends has a toggle.

### Record the forced tool on `ChatRequest`

Repeating the instruction on every later request was rejected because the
instruction applies to one request only, and the model would keep reading it for
the rest of the conversation.

### Record where a response was continued

Repeating the `Continue` message on every later request would preserve the
continuation's reasoning, but later requests would also have to omit the
reasoning completed before the interruption, trading one block for another.

### Record a restarted response's reasoning without its signature

Leaving the failed attempt intact and dropping the signature on the restarted
response was rejected because later requests would send the failed attempt's
reasoning in place of the reasoning behind the actual answer, directly before a
tool call or text it did not produce.
Whether the API accepts that block is unknown.

### Declare every configured tool in `tools` with `defer_loading`

Anthropic recommends this for tools known at the first request, where
`tool_addition` offers a tool by name.
Rejected for four reasons:

- It sends Anthropic the definition of disabled tools.
- A changed definition still modifies top-level `tools`, dropping all earlier
  reasoning.
- Adding the first deferred tool rebuilds the prompt cache unless every
  conversation declares a placeholder tool that is never offered
  (W-0syy232#a-conversation-s-first-deferred-tool).
- Anthropic rejects a `tools` list where every tool is deferred, so a
  conversation starting without tools cannot use it.

### Turn-scoped system messages (`clear_at`)

Turn-scoped system messages are dropped from the model's view after the next
user message.
Config changes persist across turns, so they have no use for it.

## Non-Goals

- **Reasoning effort.** It stays a top-level value, and changing it invalidates
  the prompt cache without dropping reasoning.
  Appending it is future work for models that cannot turn thinking off.
- **Recording an MCP tool's definition.** JP reads the definition from the
  server on every request, so a server that changes a definition alters what an
  earlier request sent (T-256gv0n).
- **The subscription route.** Claude Code builds that request, and JP keeps
  sending it the current state.
  System text can be appended there through a transcript record (T-1va4c21);
  tool changes cannot, because Claude Code rebuilds `tools` from what JP's MCP
  server lists (T-26e7tdz).
- **Bedrock and Vertex.** JP talks to the Claude API.
- **Withdrawing a removal notice.** Text removed and applied again is sent again
  in full.
- **OpenAI.** It has its own wire formats and its own RFD.
- **The Claude Mythos models.** JP does not test or support them.

## Risks and Open Questions

### A removal notice can be ignored

A model can keep following system text after a notice states it was removed.
In the runs where this happened, the model mistook the system message for part
of the user turn and refused to let a user override the system prompt
(W-0syy232#why-a-model-keeps-following-removed-text).
An instruction to a model is best effort, and so is its removal.

Each model's wording rests on four runs per wording and model, tested on
tagged-section removals.
Claude Fable 5, Opus 5, and Opus 4.8 have not been tested.
Reports of ignored removals would motivate making the wordings configurable so
JP does not need to tune a new wording for every model.

### The design was probed with single runs

W-0syy232 records the API probes that validated this design.
Most results are single runs against Claude Fable 5.2.
The recorded tests in phases 3 to 5 repeat them.

### A system message after a tool result

Claude Sonnet 5.5 and Haiku 5.5 can treat a system message placed directly after
a tool result as untrusted text and ignore it.
Normal config deltas are recorded before a turn's chat request, so their
directives follow the user message.
A mid-turn config change made by a tool ([RFD 078]) lands after a tool result.
No request with a system message in that position has been tested against the
API.

### A directive after an assistant message that ends the request

A directive whose anchor follows an assistant message needs a later user
message.
A request ends with an assistant message only when continuing an interrupted
response, and JP records no config change between a response and its
continuation, so no request ends on such a directive.

## Implementation Plan

Five parts of this design are on `main` ahead of the phases:

- `drop_block`, its beta header, and logging of `input_transformations`
  (T-1xtdncy)
- The rule for a request with thinking off (T-0q1k0j4)
- The rule for a continued response (T-1zha804)
- The rule for a response that starts over (T-23tak9m)
- The request-extension test helper (T-1zgv8kt)

### Phase 1: Fork support

In the `async-anthropic` fork, add `MessageRole::System`, `tool_addition` blocks
carrying a definition or naming a tool, and `tool_removal` blocks naming a tool.
Independently mergeable.

### Phase 2: Gates

Add the `mid_conversation_system` flag to the eight models in the model override
table.
T-1xtdncy already adds `thinking-binding-controls-2026-08-01` to requests
carrying `block_binding`.
Independently mergeable.

### Phase 3: System text

Populate top-level `system` from `initial`, append `role: system` messages with
per-model removal notices, and compute placement on the rendered messages.
A recorded rejection in a request containing system messages pins how the repair
interprets the error position.
Tests pin that a later section reusing a tag leaves an earlier removal notice
unchanged, and that a change of order alone sends nothing.
Done when the scenario of `test_prefix_mismatch_after_a_system_prompt_change`,
using a config delta, extends its first request and keeps the thinking from both
answers.
Depends on [RFD 105] phase 1 and phases 1 and 2.

### Phase 4: Tools

Populate top-level `tools` from `initial`, append tool blocks, and add the
`inline-tools-2026-09-15` header to requests carrying them.
Recorded tests cover a tool that is offered, withdrawn, and offered again, a
definition that changes, and a conversation that starts without tools.
Done when the scenario of `test_prefix_mismatch_after_a_tool_is_added`, with the
tool enabled through a config delta, extends its first request and keeps the
thinking from both answers.
Depends on [RFD 105] phase 2 and phase 3.

### Phase 5: Forced tool calls

Send the forced-tool instruction as the last system message on flagged models,
and record the reasoning of the answer and its retries without a signature.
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
