# RFD 105: Mid-Conversation Operator Directives

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-08-26
- **Summary**: Hands config changes made in a running conversation to providers
  in position, so a provider can append them.

## Summary

JP derives **operator directives** (changes to system content, tool
availability, and request parameters) from the config deltas in the conversation
stream, and hands them to providers at the position where they took effect.
A provider either appends a change to its request or sends the current state, as
every provider does today.
This RFD defines the directives and the provider boundary.
Every provider starts by sending the current state, so requests stay as they are
until a provider opts in.

## Motivation

JP builds every request from the final merged config, and system content, the
tool list, and request parameters all sit ahead of the messages.
So each of these, run in a running conversation, rewrites the start of the
request:

- `jp config set --conversation assistant.system_prompt_sections...`
- `--cfg` overrides on a query, including a config file that adds instructions
- `jp q --tool c` / `--no-tool c`
- `jp q -r low` / `-r max`
- Access grant revocation ([RFD 076]) and tool config mutation ([RFD 078])

For a provider that builds its context anew on every request, that is free.
Local models are served this way, and nothing in this RFD changes it.

Two hosted APIs charge for it:

- **The prompt cache.** A cache reuses earlier work only up to the first byte
  that differs from an earlier request.
  A rewritten start costs a full cache miss on a conversation that may be dozens
  of turns long.
- **Replayed reasoning.** Claude models with preserved thinking bind each
  replayed `thinking` block to the `system`, `tools`, and messages before it
  ([prefix checks][anthropic-prefix]).
  Claude Fable 5.2 rejects a request that fails that check, and JP's repair
  omits the reasoning after the change from the conversation (T-1p4mce7).
  From GPT-6.2 on, OpenAI removes every replayed reasoning item that follows an
  edit ([keep the prefix unchanged][openai-prefix]).

Both APIs offer forms that add a change at a point in the conversation and leave
everything before it as it was.
Anthropic, for example, accepts system instructions and tool additions and
removals inside `messages` ([anthropic-midconv]).
The forms differ per provider in wire shape, placement rules, and model support.
What they share is position: a change applies from a point in the conversation
onward.

JP already stores configuration by position: `ConfigDelta` entries sit between
events in the conversation stream ([RFD 054]).
What is missing is a boundary that carries that position to providers.
`ThreadParts` hands them `system_parts` rendered from the final config, and
`ChatQuery::tools` holds only the tools enabled at the end; the struct's own
`TODO` asks whether tools should come from the stream instead.

Without a shared boundary, each provider that adopts such a form reads the
config stream itself and derives the changes its own way.

## Design

### What the user sees

Nothing.
Every provider sends the current state, as it does today.
A provider-specific RFD turns on appending for that provider.

Nothing is added to the stored conversation.
Directives are derived from the config deltas the stream already holds.

### Operator directive

An **operator directive** is a change to operator-level state that takes effect
at a specific position in the conversation stream.
Operator-level state has three kinds:

| Kind               | Config source                                                                           |
| ------------------ | --------------------------------------------------------------------------------------- |
| System content     | `assistant.system_prompt`, `assistant.system_prompt_sections`, `assistant.instructions` |
| Tool availability  | `conversation.tools` enablement ([RFD 081])                                         |
| Request parameters | `assistant.model.parameters`                                                            |

A directive is derived, not stored.
Operator state at any stream position is a function of the merged config at that
position, and the difference between consecutive positions is the directive.
`ConversationStream::iter()` already yields the accumulated `PartialAppConfig`
per event.

A directive is anchored where its `ConfigDelta` sits: after the preceding event
and before the following event.
Consecutive deltas with no provider-visible event between them collapse into one
directive.
Derivation runs on the projected, provider-visible stream, so an internal event
between two deltas never splits them into two adjacent directives.
A delta that changes no operator state yields none.

Anchoring reports where a change happened, not where it may be sent.
Placement rules are API-specific, so moving a directive to a position the API
accepts is the provider's job.

### System units

System content is compared in **units**: `assistant.system_prompt` is one unit,
and each section and each instruction is one.

```rust
/// One rendered unit of system content.
pub struct SystemUnit {
    /// The unit's tag, when it has one.
    pub tag: Option<String>,
    /// The unit's title, when it has one.
    pub title: Option<String>,
    /// The text sent to the model.
    pub text: String,
}
```

Two units are the same when their text is the same.
Editing a unit is a removal plus an addition.
A removed unit carries its tag, title, and text, so a provider that appends can
name what was removed.

The units of a state are in the order JP renders them today:
`assistant.system_prompt` first, then the sections and instructions sorted by
their `position`.
A change can therefore put a new unit between two existing ones, or reorder
units without changing any text.

The `Tool Usage` section is a unit like any other, with one rule of its own: it
is part of the state from the first position at which a tool is enabled, and it
stays when the last tool is disabled.
Its text holds whether or not a tool is offered.

### Operator state and directives

```rust
/// Operator-level state at one position in the stream.
pub struct OperatorState {
    /// System content units, in the order they are rendered.
    pub system: Vec<SystemUnit>,
    /// Names of the tools offered to the model.
    pub tools: BTreeSet<String>,
    /// Request parameters, resolved from the config at this position.
    pub parameters: ParametersConfig,
}

/// The change in operator state at one position.
pub struct Directive {
    /// Operator state from this position on.
    pub state: OperatorState,
    /// Units in `state.system` that were absent from the preceding state, in order.
    pub system_added: Vec<SystemUnit>,
    /// Units from the preceding state that are absent from `state.system`, in order.
    pub system_removed: Vec<SystemUnit>,
    /// Tools in `state.tools` that were absent from the preceding state.
    pub tools_offered: Vec<String>,
    /// Tools from the preceding state that are absent from `state.tools`.
    pub tools_withdrawn: Vec<String>,
}
```

One directive carries every kind that changed at its position.
It is not shaped after any provider's wire format: a provider splits it into
whatever messages or blocks its API needs, including sending different kinds in
different places.

A directive carries the state it leads to as well as the changes, because the
changes alone lose two things:

- **Order.** `system_added` does not say where a unit sits among the others, and
  a change of `position` alone adds and removes nothing.
  `state.system` holds the resulting order.
- **A cleared parameter.** A partial config cannot tell a field that a delta
  cleared from one it left alone.
  In `state.parameters` a cleared `max_tokens` reads as unset.

Parameters therefore have no change list.
A provider that appends a parameter compares `state.parameters` with the
preceding state, so supporting a new appendable parameter in a provider requires
no boundary change.

### Provider boundary

```rust
pub struct ThreadParts {
    /// Operator state at the first event.
    ///
    /// Under a summary that opens the conversation, the state at the end of
    /// the turns it covers.
    pub initial: OperatorState,
    /// Events, with the directives anchored between them.
    pub items: Vec<ThreadItem>,
    pub attachments: Vec<Attachment>,
}

pub enum ThreadItem {
    /// An event, with the config in effect when it was recorded.
    Event(ConversationEventWithConfig),
    Directive(Directive),
}

impl ThreadParts {
    /// The state of the last directive, or `initial` when there is none.
    pub fn current(&self) -> &OperatorState;
}
```

An event keeps the config it was recorded under, as the events of `ThreadParts`
do today.
A provider reads more from that config than operator state.
The Anthropic provider, for example, reads each event's model to decide whether
its reasoning can be sent back, which a conversation continued after a turn from
another provider depends on.

`ChatQuery::tools` becomes the **catalogue**: every tool configured for the
conversation, enabled or not, with its definition.
Which tools are offered, and from where, comes from `initial.tools` and the
directives.
Names that are absent from the catalogue, such as tools of an MCP server that
failed to start, are removed from every state and every directive before a
provider sees them, and logged.

Deciding *what* changed and *where* happens once, in `jp_conversation`.
Deciding *how* to send it is each provider's choice.

> [!TIP]
> [RFD 065] records attached resources on the `ChatRequest` of the turn that
> attached them, and removes `attachments` from `ThreadParts`.

### A summary that opens the conversation

A summary ([RFD 064]) replaces the turns it covers with one synthetic request
and response.
`projection::apply` inserts that pair at the first event of the range and passes
the config deltas of the range through after it, so their directive is anchored
directly after the summary.

When the summary covers the conversation from its first turn, that directive is
folded into `initial`.
The state a provider starts from is then the state at the end of the summarized
turns, and the changes made in those turns are not emitted individually.
The directive also holds a change recorded for the first turn kept after the
summary, since a delta is recorded before its turn's first event.

For a provider that appends, this is where its top-level values catch up with
the config, and where removed system text is dropped from the request.
It costs replayed reasoning nothing beyond what the summary costs: the summary
rewrites the conversation from its first message, so the reasoning of the turns
kept after it no longer matches either way.
The top-level values are cached again once.

A summary that starts at a later turn folds nothing, and neither does a
compaction that only strips reasoning or tool calls.

### Two ways to send a kind

A provider sends each kind in one of two ways.

**It sends the current state.** `current()` is what providers send today:

| Kind       | Sent as                                           |
| ---------- | ------------------------------------------------- |
| System     | `current().system` in the provider's system field |
| Tools      | The catalogue filtered to `current().tools`       |
| Parameters | `current().parameters` as request fields          |

A provider that appends nothing calls `current()` once and ignores directives.
All eight providers start there, and a provider whose API has no use for
position stays there.

**It appends.** The provider takes the kind's top-level values from `initial`,
and renders each directive at or after its anchor.
Four rules keep an appended request an extension of the one before it:

1. The provider chooses per kind from the model, its settings, and `initial`.
   These stay the same from one request to the next; `initial` changes only with
   a summary that opens the conversation, which rewrites the start of the
   request anyway.
   It never chooses from the directives in the thread: a later change must not
   alter how an earlier one was sent.
2. A provider that appends a kind renders every addition to it and every removal
   from it.
   A change its API has no form for, such as the removal of system text, is
   stated in text.
   A change of order alone has no content to append, and is not rendered.
   The provider never retracts or mutates previously sent content.
3. The top-level values come from `initial`, not `current()`.
   Otherwise the start of the request changes anyway.
4. What the provider sends for a directive depends only on that directive and
   preceding states.
   A later directive never changes the wording or the place of an earlier one.

There is no shared capability registry.
Each provider checks its own model and header gates.
Revisit that when two providers share a gate.

## Drawbacks

**A larger boundary for no change yet.** Eight providers cross it, and until a
provider opts in, all eight only send the current state.

**The catalogue includes tools the user did not enable.** Building it can mean
listing tools from MCP servers whose tools are all disabled.

**Derivation on every request.** Directives are recomputed from the stream each
time.
The cost is linear in the number of config deltas, which is small next to
rendering the events themselves.

**An appended change stays.** A provider that appends keeps every earlier change
in its request, including text that a later change removed, and keeps units in
the order it sent them.
Only a summary that opens the conversation clears both.
That is the provider's trade, and each provider RFD weighs it.

## Alternatives

**Each provider reads the config stream itself.** Anthropic's `convert_events`
already reads per-event config.
Rejected: every adopting provider derives the same changes again, with its own
anchoring bugs.

**Directive blocks shaped after one provider's wire format.** An enum of `Text`,
`ToolAddition`, and `ToolRemoval` mirrors Anthropic's content blocks.
Rejected: Anthropic's own effort change does not fit it, since it sits on the
message and not in `content`, so every new form would change the boundary.

**Typed per-parameter items** (`Effort(ReasoningEffort)`).
Simpler to match on.
Rejected for the same reason.
Revisit if two parameter fields ever need different anchoring.

**A directive that carries only what changed.** The added and removed units, the
offered and withdrawn tools, and a partial config for parameters.
Rejected: the changes do not say where a new unit sits among the others, or that
a parameter was cleared, so the current state cannot be rebuilt from them.

**Append a kind only when every change in the thread can be appended.** A
provider would look at all directives of a kind, and send the current state for
the whole request as soon as one of them has no native form.
Rejected for two reasons.
A later change would remove messages the provider already sent, and on an API
that checks replayed reasoning that invalidates the reasoning after them.
Furthermore, removing system text is the change APIs most often lack a native
form for; falling back to the current state would force every conversation that
removes system text to rewrite its prefix.

**System content as first-class stream events.** An `EventKind::SystemMessage`
would make ordering intrinsic.
Rejected: it duplicates config as a source of truth for the same content,
changes the durable on-disk format, and collides with `jp config set
--conversation`.

**Remove `assistant.system_prompt` in favor of sections.** As a single unit, any
edit to the prompt is a removal plus an addition, so a config file that appends
one paragraph to it sends the whole prompt again.
Finer units would send only what changed.
This needs a config migration, so it is deferred.
Deferring costs tokens in the request, not correctness.

## Non-Goals

- **Appending for any provider.** Each provider gets its own RFD.
- **Changing models mid-conversation.** The model is not a request parameter,
  and caches are per model anyway.
- **Inputs that belong to one request.** A forced tool call (`jp q -u`) and a
  response schema are not operator state, and yield no directive.
- **Attachments.** [RFD 065] keeps them out of the first user message.
- **Tool discovery.** A third enablement state (in the catalogue, permitted, not
  offered until the model asks) is its own design.

## Risks and Open Questions

**Catalogue reproducibility.** A provider that sends the catalogue ahead of its
messages needs the catalogue to remain identical across requests.
Tool definitions come from three tiers:

| Source    | Definition lives in                                    | Reproducible from stream?  |
| --------- | ------------------------------------------------------ | -------------------------- |
| `local`   | `ToolConfig`, durable in `base_config.json` and deltas | Yes                        |
| `builtin` | `ToolConfig`, defaults from the JP binary              | For a given binary version |
| `mcp`     | Fetched from the server each turn                      | No                         |

An MCP server that is offline, slow, or returns tools in a different order
changes the catalogue.
This RFD does not record definitions, so providers own the consequences.

**Anchoring under compaction.** `projection::apply` passes `ConfigDelta` through
verbatim and in position, and `assign_turn_indices` gives it the current turn
index without opening a turn, so a directive survives compaction ([RFD 064]).
A delta inside a range that a summary replaces lands after the summary, as [A
summary that opens the conversation](#a-summary-that-opens-the-conversation)
describes.
The invariant to test: absent a new compaction, repeated derivations are
identical.

**Unit identity.** System units are compared by their text.
If a section's rendering ever depends on anything but its config, every request
sees a removal plus an addition.

## Implementation Plan

**Phase 1: System and parameter directives.** `SystemUnit`, `OperatorState`,
`Directive`, `ThreadItem`, and `ThreadParts::current()` in `jp_conversation`;
derive system and parameter directives.
`build_sections` moves from `jp_cli` to `jp_conversation`, so the state at each
position comes from the function that builds the system content today.
All eight providers send `current()`.
Requests are byte-identical, with one exception: the `Tool Usage` section stays
once a tool was enabled.
Before the providers move, tests pin today's requests for four cases: a unit
inserted between two others, a change of `position` alone, a parameter that is
set and later cleared, and a conversation with turns from two providers.
Independently mergeable.

**Phase 2: Tool catalogue and tool directives.** `ChatQuery::tools` carries the
catalogue; derive tool directives; remove names absent from the catalogue.
Providers filter the catalogue to `current().tools`.
Requests are byte-identical.
Depends on phase 1.

**Phase 3: Derivation tests.** Anchoring, collapse of consecutive deltas, deltas
that change nothing, and stability across compaction and turn pruning.
A config change inside a summarized range is tested twice: under a summary that
opens the conversation, and under one that starts at a later turn.
Can land alongside either phase.

## References

- [Mid-conversation system messages and tool changes][anthropic-midconv]: an
  example of forms that append
- [Prefix checks on thinking blocks][anthropic-prefix]: what a rewritten start
  costs on Claude models with preserved thinking
- [Keep the prefix unchanged][openai-prefix]: what OpenAI counts as an edit
- [RFD 054]: config deltas positioned in the conversation stream
- [RFD 064]: compaction projection
- [RFD 065]: attachments recorded on the turn that attached them
- [RFD 076]: access grant revocation as a mid-conversation tool change
- [RFD 078]: tool config mutation as a mid-conversation tool change
- [RFD 081]: tool enablement state

[RFD 054]: 054-split-conversation-config-and-events.md
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 076]: 076-tool-access-grants.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 081]: 081-decompose-tool-enable-into-state-and-allow_toggle.md
[anthropic-midconv]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
[anthropic-prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
[openai-prefix]: https://developers.openai.com/api/docs/guides/keep-prefix-unchanged
