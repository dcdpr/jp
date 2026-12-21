# RFD D71: Anthropic Mid-Conversation Directives

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-08
- **Extends**: [RFD 105]
- **Summary**: The Anthropic provider appends config changes to a running
  conversation, so replayed reasoning and the prompt cache survive them.

## Summary

The Anthropic provider appends the operator directives of [RFD 105] to its
requests: system text as `role: system` messages, and tool changes as
`tool_addition` and `tool_removal` blocks.
Top-level `system` and `tools` then stay as they were on the conversation's
first request, and each request extends the one before it.
Reasoning that still fails Anthropic's check is dropped by the API, not
rejected.

## Motivation

Claude models with preserved thinking check every replayed `thinking` block
against the content that preceded it when it was produced: `system`, `tools`,
and every earlier message ([prefix checks][anthropic-prefix]).
Seven models run the check: Claude Fable 5.2, Mythos 5.2, Fable 5.1, Mythos 5.1,
Opus 5.5, Sonnet 5.5, and Haiku 5.5.
Fable 5.2, Mythos 5.2, and Mythos 5.1 reject a request that fails it with a 400;
the other four reject it or pass the stale reasoning to the model.

JP builds `system` and `tools` from the final merged config, so a config change
in a running conversation changes both for every earlier block:

- `--cfg` on a query that adds or removes system prompt text
- `jp config set --conversation ...`
- `jp q --tool c` / `--no-tool c`

On Fable 5.2 each of these costs a rejected request, and JP's repair omits the
reasoning after the change from the conversation permanently (T-1p4mce7).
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
The one difference the helper accepts in `tools` is a deferred tool that no
message refers to, which Anthropic excludes from its check.
Recorded tests send `thinking.block_binding.prefix_mismatch_behavior = "error"`,
so a request that breaks the rule fails the test with Anthropic's own 400.

### Gates

The capabilities API does not report support for system messages in `messages`.
A flag joins the model override table, and `derive_features` copies it into
`ModelDetails::features`:

- `mid_conversation_system`: Fable 5.2, Mythos 5.2, Fable 5.1, Mythos 5.1, Fable
  5, Mythos 5, Opus 5.5, Opus 5, Opus 4.8, Sonnet 5.5, and Haiku 5.5.

A model without the flag gets the current state, as today.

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
A directive that only changes the order of units sends nothing: text the model
has read cannot be moved.

Anthropic has no form for removing system text, so a removal is stated.
The sentence names the unit by its tag, else its title, else its opening words:

| Unit has | Sentence                                                                        |
| -------- | ------------------------------------------------------------------------------- |
| A tag    | ``The `voice` section of the system prompt has been removed.``                  |
| A title  | `The "Tool Usage" section of the system prompt has been removed.`               |
| Neither  | `The system prompt text that begins "You are an expert code" has been removed.` |

- The opening words are the first 60 characters of the unit's content, truncated
  at a word boundary.
- When another unit in the preceding state has the same tag or title, the
  sentence adds the opening words.
- A directive that removes a unit and adds one under the same tag or title says
  that the section is replaced by the text that follows.
- A sentence is built from its directive and the preceding state, as [RFD 105]
  requires of everything a provider appends.
  A section that reuses the tag later leaves the sentence as it was sent.

`assistant.system_prompt` is one unit without a tag or title.
A config file that appends to it therefore sends the whole prompt again, with a
sentence that it replaces the text that begins with the old opening words.

These sentences are part of every later request.
Rewording one in a JP release changes an earlier message of running
conversations once.

### Tools

The `tools` array is the catalogue of [RFD 105], in an order that does not
depend on enablement:

- A tool in `initial.tools` is declared normally.
- Any other catalogue tool is declared with `defer_loading: true`.
  Anthropic keeps a deferred definition out of the model's context, and out of
  its check, until a message refers to it.
- A tool that joins the catalogue later is declared with `defer_loading: true`
  as well.
  It changes the `tools` array, and not what Anthropic checks.

`tools_offered` becomes `tool_addition` blocks and `tools_withdrawn` becomes
`tool_removal` blocks, each naming the tool with a `tool_reference`.
They share the system message with any text of the same directive.
The cache breakpoint on `tools` moves to the last tool that is not deferred,
since a deferred tool cannot carry `cache_control`.

Anthropic rejects a `tools` array in which every tool is deferred.
A conversation that starts with no tool enabled therefore gets the current state
for tools: the array is the catalogue filtered to `current().tools`, as today.

### Placement

A system message with content must directly follow a user message, including one
that carries tool results, and must end `messages` or directly precede an
assistant message.

The provider places each directive's message directly after the first user
message at or after the directive's anchor.
Directives that land on the same user message share one system message, in
order.
A directive anchored before the first user message is part of `initial`, and so
is the one that directly follows a summary opening the conversation ([RFD 105]).

Placement is computed on the messages as they are sent, after empty events are
omitted and messages of one role are merged.
A user message that is not sent cannot carry a system message after it.

The position depends only on the events up to that user message, so a message
lands in the same place on every later request.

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
The position in Anthropic's error counts a system message as part of the message
before it, so once a request holds system messages the repair omits every
thinking block, as Anthropic advises.

### Text JP adds for one request

Two kinds of request carry text that is not derived from the stream, so later
requests do not carry it:

- **A forced tool call (`jp q -u`)** on a model that rejects a forced
  `tool_choice` while thinking.
  JP adds an instruction to call the tool, and a retry prompt when the model
  does not call it.
- **A continued response**, after a stream error or an interrupt.
  JP sends the partial response without its thinking, followed by a `Continue`
  user message.

Reasoning produced by such a request follows text the next request lacks, so it
fails the check from then on.
Two rules keep that from costing more than the one response:

- **The forced-tool instruction is the last message of the request.** On a model
  with `mid_conversation_system`, JP sends it as a `role: system` message at the
  end of `messages`.
  In top-level `system`, where it is today, it changes what every earlier block
  is checked against, for that one request.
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

Checked against `claude-fable-5-2` on 2026-12-08, with `prefix_mismatch_behavior
= "error"`:

| Request                                                               | Answer                                  |
| --------------------------------------------------------------------- | --------------------------------------- |
| The instruction in top-level `system`, after a turn with thinking     | 400                                     |
| The instruction as the last system message                            | 200, with the tool call                 |
| The tool result, with the thinking of the forced call                 | 400                                     |
| The tool result, without it                                           | 200, without a thinking block           |
| The turn after a continued response, with the continuation's thinking | 400                                     |
| The same turn, without it                                             | 200                                     |
| The next turn, in both cases                                          | 200, with thinking, and nothing dropped |

### A response that starts over

A stream can fail after a `thinking` block is complete and before the response
stores anything else, for example while tool call arguments are streaming.
The conversation then ends with an assistant message that holds only that
thinking.
Anthropic rejects thinking in a message that is being continued, so JP omits the
message, and the retry sends the same input as the request that failed.
No text is added, and the response starts over.

The new response is generated without thinking from the failed attempt.
A later request that replays both attempts sends the new thinking after a block
that did not precede it, so that thinking fails the prefix check from then on.

When the new response produces its first content, JP removes the signature from
thinking in the failed attempt with a patch overlay, the same mechanism thinking
repair uses.
Later requests then replay only the new response, which is what they would have
sent had the first attempt never happened.
Reasoning from the failed attempt is still stored and displayed.
A retry that fails before producing content leaves the signature in place.

Checked against `claude-fable-5-2` on 2026-12-18, with `prefix_mismatch_behavior
= "error"`:

| Request                                                   | Answer                                  |
| --------------------------------------------------------- | --------------------------------------- |
| The retry, without the thinking of the failed attempt     | 200, with thinking                      |
| The next turn, with only the thinking of the new response | 200, with thinking, and nothing dropped |
| The turn after that                                       | 200, and nothing dropped                |

A request that replays the thinking of both attempts was not sent.
Anthropic documents the rule it breaks: each thinking block in a request, apart
from the first, must follow the same thinking block as when it was produced
([prefix checks][anthropic-prefix]).

### What still changes an earlier part of the request

| Change                                                              | Effect on Fable 5.2                            |
| ------------------------------------------------------------------- | ---------------------------------------------- |
| A compaction ([RFD 064]) that summarizes or strips turns        | Reasoning of the turns after it is dropped     |
| A model switch, or a credential fallback to another account         | Reasoning the new model cannot read is dropped |
| A JP release that rewords a tool description or a removal sentence  | Earlier reasoning is dropped once              |
| An MCP server that changes the definition of a tool already offered | Earlier reasoning is dropped once              |
| A tool enabled in a conversation that started with none             | Earlier reasoning is dropped once              |
| The first request after this RFD lands, in an existing conversation | Earlier reasoning is dropped once              |
| A reasoning effort change                                           | None: `effort` is outside the check            |

Each conversation keeps working.

A summary that opens the conversation also brings top-level `system` and `tools`
up to the state at the end of the turns it covers ([RFD 105]).
That is where removed system text is dropped from the request.

## Drawbacks

**Context grows.** Removed text stays in the request, and a config file applied,
replaced, and applied again sends its text twice.
A compaction that only strips reasoning or tool calls leaves that text in place.

**A removal is advice.** The model still reads the removed text and a sentence
that asks it to disregard it.
A tool removal is the exception: `tool_removal` withdraws the tool.

**JP's wording becomes history.** The removal sentences and every tool
description are part of what later reasoning is checked against.

**Tool changes depend on a beta.** If its shape changes, requests that carry
tool forms fail until JP is updated.

**The beta headers cannot be switched off.** A gateway behind `base_url` that
rejects a beta header fails every request that carries it.
The same holds for every other protocol field JP sends.

**The request carries every catalogue tool.** Deferred definitions cost bytes,
not context.

**`drop_block` hides a change JP keeps making.** Anthropic advises against
leaving it on for that reason.
The test helper and `"error"` in recorded tests are what catches such a change.

## Alternatives

**Rewrite `system` when text is removed.** The request then matches the config
exactly.
Rejected: the rewrite drops all earlier reasoning, so applying a config file
with another role halfway through a conversation would discard the reasoning
built up before it.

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
Rejected: `-u` binds one turn, and the model would read the instruction for the
rest of the conversation.

**Record where a response was continued.** Every later request then repeats the
`Continue` message, which keeps the continuation's reasoning.
Rejected: later requests would also have to omit the reasoning the interrupted
response completed, as the continuation request does, so the marker trades one
block for another.

**Record the reasoning of a restarted response without its signature**, as for a
continued response.
Rejected: later requests would replay reasoning from the failed attempt instead
of reasoning behind the actual answer, right before a tool call or text it did
not produce.
Whether the API accepts that thinking block is unknown.

**Define every tool by value in a `tool_addition` block.** Rejected for tools
known at the first request: Anthropic recommends declaring them up front.
It is the form for tools whose definition can change, which is future work.

**Turn-scoped system messages (`clear_at`).** A message that the model stops
reading after the next user message.
Config changes persist, so they have no use for it.

## Non-Goals

- **Reasoning effort.** It stays a top-level value, and a change costs the cache
  and no reasoning.
  Appending it is future work, for the models that cannot turn thinking off.
- **MCP tools defined by value.** A server that returns a different definition
  for a tool already offered still changes `tools`.
- **The subscription route.** Claude Code builds that request, and JP keeps
  sending it the current state (T-1va4c21).
- **Bedrock and Vertex.** JP talks to the Claude API.
- **A note that withdraws a removal.** Text removed and applied again is sent
  again in full.
- **OpenAI.** It has its own forms and its own RFD.

## Risks and Open Questions

### A never-offered deferred tool

Another harness declares a deferred placeholder tool from the first request,
because it measured a full cache miss on the first tool change without one.
Phase 4 measures `cache_read_input_tokens` across the first tool change of a
conversation whose catalogue tools are all enabled, before choosing.

### A system message that ends a request

An open report ([anthropics/anthropic-sdk-python#2080]) shows that a `role:
system` message that ends a request right after a user text message is not read
back from the cache on the next request.
The same report shows the entry is reused when the system message follows a
`tool_result`.
A change made with a new chat request is in that position, so the next request
writes that message and the messages after it to the cache again.
The miss covers one turn, not the conversation; Phase 3 measures it.

### A system message after a tool result

Claude Sonnet 5.5 and Haiku 5.5 can treat a system message placed right after a
tool result as untrusted text and ignore it.
Config deltas are recorded before a turn's chat request today, so a directive
follows the user's own message.
A config change made inside a turn ([RFD 078]) would land after a tool result.

### A directive with no later user message

A directive anchored after the last user message has no place the API accepts.
The provider holds it until the next user message is sent.
This does not arise while deltas are recorded with a chat request.

### The order of deferred tools

Anthropic documents that an unreferenced deferred tool can be added or removed
without a change.
Whether its position among the other tools matters is not documented.
Phase 4 records a request with a deferred tool inserted between two others.

## Implementation Plan

**Phase 1: Fork support.** In the `async-anthropic` fork: `MessageRole::System`;
`tool_addition` and `tool_removal` blocks by reference; `defer_loading` on
tools.
Independently mergeable.

**Phase 2: Gates.** The `mid_conversation_system` flag on the eleven models.
T-1xtdncy adds `thinking-binding-controls-2026-08-01` to the requests that carry
`block_binding`.
Independently mergeable.

**Phase 3: System text.** Top-level `system` from `initial`, the system
messages, the removal sentences, placement on the messages as sent, and the
repair's rule for requests that hold system messages.
Tests pin that a section reusing a tag later leaves an earlier removal sentence
as it was sent, and that a change of order sends nothing.
Done when the scenario of `test_prefix_mismatch_after_a_system_prompt_change`,
with the change made through a config delta, extends its first request and keeps
both answers' thinking.
Depends on [RFD 105] phase 1 and phases 1 and 2.

**Phase 4: Tools.** The catalogue array with deferral, the tool blocks, the
`inline-tools-2026-09-15` header on the requests that depend on it, the current
state for a conversation that starts without tools, and the breakpoint move.
From this phase on the test helper accepts a deferred tool that no message
refers to.
Done when the scenario of `test_prefix_mismatch_after_a_tool_is_added`, with the
tool enabled through a config delta, extends its first request and keeps both
answers' thinking.
Depends on [RFD 105] phase 2 and phase 3.

**Phase 5: Forced tool calls.** The instruction as the last system message on a
model with the flag, and the reasoning of the answer and of its retries recorded
without a signature.
Depends on phases 1 and 2.

The same rule for a continued response, and the patch for a response that starts
over, need none of these phases, and each is fixed as a bug of its own.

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
- [anthropics/anthropic-sdk-python#2080]: a system message that ends a request
  is not read back on the next turn

[RFD 064]: ../064-non-destructive-conversation-compaction.md
[RFD 065]: ../065-typed-resource-model-for-attachments.md
[RFD 078]: ../078-tool-config-mutation.md
[RFD 105]: ../105-mid-conversation-operator-directives.md
[anthropic-change]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
[anthropic-fix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
[anthropic-midconv]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
[anthropic-prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
[anthropics/anthropic-sdk-python#2080]: https://github.com/anthropics/anthropic-sdk-python/issues/2080
