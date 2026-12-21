# RFD 105: Mid-Conversation Operator Directives

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-08-26
- **Extended by**: [RFD 152]
- **Summary**: Derives mid-conversation config changes as positioned operator
  directives so providers can append them without rewriting the request prefix.

## Summary

JP derives **operator directives** (changes to system content, tool
availability, and request parameters) from `ConfigDelta` entries in the
conversation stream and passes them to providers at the stream position where
each change takes effect.
A provider either appends each directive in place or sends the final resolved
state at the start of the request.
All providers initially send the final state, leaving existing wire requests
unchanged until a provider opts in to appending.

## Motivation

JP builds every request from the final merged config, placing system content,
the tool list, and request parameters ahead of the messages.
Running any of the following mid-conversation rewrites the request prefix:

- `jp config set --conversation assistant.system_prompt_sections...`
- `--cfg` overrides on a query, including a config file that adds instructions
- `jp q --tool c` / `--no-tool c`
- `jp q -r low` / `-r max`
- Access grant revocation ([RFD 076]) and tool config mutation ([RFD 078])

Local model servers rebuild context on every request, so rewriting the prefix
has no cost.
Hosted APIs penalize prefix rewrites in two ways:

- **Prompt cache invalidation.** A prompt cache reuses earlier work only up to
  the first byte that differs from a previous request, so rewriting the prefix
  triggers a full cache miss.
- **Replayed reasoning invalidation.** Claude models with preserved thinking
  bind each replayed `thinking` block to the preceding `system`, `tools`, and
  messages ([prefix checks][anthropic-prefix]), and Claude Fable 5.2 rejects
  mismatches so JP omits subsequent reasoning (T-1p4mce7).
  From GPT-6.2 onward, OpenAI drops every replayed reasoning item after an edit
  ([keep the prefix unchanged][openai-prefix]).

Anthropic and OpenAI both support appending mid-conversation changes without
mutating earlier messages.
Anthropic, for example, accepts system instructions and tool additions or
removals inside `messages` ([mid-conversation system
messages][anthropic-midconv]).
Wire shapes, placement rules, and model support differ per provider, but every
provider needs the same input from JP: what changed and where in the
conversation it took effect.

JP stores configuration by position through `ConfigDelta` entries between events
in the conversation stream ([RFD 054]), but the provider boundary drops that
position.
`ThreadParts` passes `system_parts` rendered from the final config, and
`ChatQuery::tools` holds only the tools enabled at the end of the conversation.
Without a shared boundary, each adopting provider would have to read the config
stream and derive mid-conversation changes independently.

## Design

Directives are derived at request time from `ConfigDelta` entries in the
conversation stream, leaving the on-disk conversation format unchanged.
Each provider either sends the final resolved state or appends directives in
place.

### Operator directives

An **operator directive** is a change to operator-level state that takes effect
at a specific position in the conversation stream.
Operator-level state has three kinds:

| Kind               | Config source                                                                           |
| ------------------ | --------------------------------------------------------------------------------------- |
| System content     | `assistant.system_prompt`, `assistant.system_prompt_sections`, `assistant.instructions` |
| Tool availability  | `conversation.tools`: enablement ([RFD 081]) and tool definitions                   |
| Request parameters | `assistant.model.parameters`                                                            |

Operator state at any stream position is derived from the merged config at that
position, and a directive is the difference between consecutive positions.

Each directive is anchored at its `ConfigDelta` position, between the preceding
and following provider-visible events.
Consecutive deltas with no provider-visible event between them collapse into one
directive.
Because derivation runs on the projected, provider-visible stream, an internal
event between two deltas never splits them into adjacent directives.
Deltas after the last provider-visible event form a directive at the end of the
thread.
A delta that adds, removes, or changes nothing produces no directive, and
neither does one that only reorders system units (see [System
units](#system-units)).

A directive applies to every response generated after its anchor.
That includes the next response of the same turn when a tool changes the config
between a tool result and that response ([RFD 078]).

Anchoring reports where a change took effect, not where it must appear on the
wire.
Placement rules are API-specific, so each provider moves directives to valid
wire positions.

### System units

System content is compared in **units**: `assistant.system_prompt` is one unit,
and each section and instruction is one unit.

```rust
/// One rendered unit of system content.
pub struct SystemUnit {
    /// Tag the unit is rendered under, if any.
    /// An appending provider names a removed unit by its tag.
    pub tag: Option<String>,
    /// Title the unit is rendered under, if any.
    /// It names a removed unit that has no tag.
    pub title: Option<String>,
    /// Rendered text sent to the model.
    /// Two units are the same unit when their text is equal.
    pub text: String,
}
```

Two units are equal when their `text` is equal.
Editing a unit produces a removal followed by an addition.
A removed unit retains its `tag`, `title`, and `text` so an appending provider
can identify what was removed.

`assistant.system_prompt` is one unit, so any edit to it removes the old prompt
and adds the new one, including a config file that appends to it.
The stream records the merged prompt, which does not say whether text was
appended or replaced.
An appending provider therefore sends the whole prompt again after an append
(see [Replacing the system prompt string with a list of
entries](#replacing-the-system-prompt-string-with-a-list-of-entries)).

Units are ordered with `assistant.system_prompt` first, followed by sections and
instructions sorted by `position`.
`position` therefore decides two things: the order of the units in a full state
(`initial` and `current()`), and the order of the units that one directive adds.

A config change that only reorders existing units is not a directive.
A provider that sends the current state renders the new order, as it does today.
An appending provider sends nothing: the units it already sent stay where they
are, and a unit added later follows them whatever its `position`.

### Operator state and directives

```rust
/// Operator-level state at one position in the stream.
///
/// `D` is the type of a tool definition.
/// It is a type parameter because `jp_conversation` does not depend on
/// `jp_tool`, which defines `ToolDefinition`.
/// Derivation only compares definitions for equality.
pub struct OperatorState<D> {
    /// System content units in render order.
    pub system: Vec<SystemUnit>,
    /// Tools offered to the model, by name, in the order of
    /// `conversation.tools`, each with its definition at this position.
    pub tools: IndexMap<String, D>,
    /// Resolved request parameters at this position.
    pub parameters: ParametersConfig,
}

/// Change in operator state at one stream position.
pub struct Directive<D> {
    /// Operator state from this position onward.
    pub state: OperatorState<D>,
    /// Units in `state.system` absent from the preceding state, in render order.
    pub system_added: Vec<SystemUnit>,
    /// Units from the preceding state absent from `state.system`, in render order.
    pub system_removed: Vec<SystemUnit>,
    /// Tools in `state.tools` absent from the preceding state.
    pub tools_offered: Vec<String>,
    /// Tools from the preceding state absent from `state.tools`.
    pub tools_withdrawn: Vec<String>,
    /// Tools in both states whose definition differs.
    pub tools_changed: Vec<String>,
}
```

One directive carries every kind that changed at its position, independent of
provider wire formats.
A provider splits the directive into whatever messages or blocks its API
requires, including placing different kinds in different parts of the request.

A directive carries the resulting `state` alongside the diff lists because the
diff lists alone lose two pieces of information:

- **Unit order.** `system_added` does not record where a new unit sits among
  existing ones.
  `state.system` holds the resulting order.
- **Cleared parameters.** A partial config cannot distinguish a field cleared by
  a delta from one left unchanged.
  In `state.parameters`, a cleared `max_tokens` reads as unset.

Parameters have no separate diff list.
An appending provider compares `state.parameters` against the preceding state,
so supporting a new appendable parameter requires no boundary change.

### Provider boundary

```rust
pub struct ThreadParts<D> {
    /// Operator state at the first event, or at the end of the summarized turns
    /// when a leading summary opens the conversation.
    pub initial: OperatorState<D>,
    /// Events with directives anchored between them.
    pub items: Vec<ThreadItem<D>>,
}

pub enum ThreadItem<D> {
    /// Event with the config active when it was recorded.
    Event(ConversationEventWithConfig),
    /// Change in operator state that applies from the next response on.
    Directive(Directive<D>),
}

impl<D> ThreadParts<D> {
    /// Operator state at the end of the stream.
    ///
    /// Equal to the state of the last directive, or to `initial` when there is
    /// none, except that its system units follow the order of the config at the
    /// end of the stream.
    pub fn current(&self) -> &OperatorState<D>;
}
```

Each event retains the config active when it was recorded because providers read
non-operator fields from it.
For example, the Anthropic provider checks the model on each event to decide
whether replayed reasoning is valid when continuing a conversation from another
provider.

Tools come from the states, and `ChatQuery::tools` is removed.
Each state holds only the tools offered at its position, so a provider never
receives the definition of a disabled tool.
Each tool definition combines three sources:

| Definition source        | Resolved from                   |
| ------------------------ | ------------------------------- |
| Conversation tool config | Merged config at that position  |
| Built-in tool defaults   | Running JP binary               |
| MCP tool metadata        | Current MCP server tool listing |

Providers instantiate `D` with `ToolDefinition` from `jp_tool`.
Because `jp_conversation` does not depend on `jp_tool` or live tool sources, the
caller supplies a resolver callback that maps a tool name and its config at a
position to `D`.

A tool whose definition cannot be resolved at a position is logged and omitted
from the state at that position, for example a tool with an invalid schema or a
tool of an MCP server that is not running.
A failure at one position does not hide the tool at a later one: where its
definition first resolves, the tool is offered.

JP starts the MCP servers that back the tools offered at the end of the stream,
as it does today, and starts no server to resolve an earlier state.
`current()` therefore holds the tools a request declares today.
An earlier state omits the tools of a server that no longer runs (see [Tool
definition reproducibility](#tool-definition-reproducibility)).

A forced tool choice can name a tool that no state offers: a disabled tool,
unless it is locked off.
That definition belongs to the one request that forces the tool, and to no
state.
`ChatQuery` carries it in a field of its own, and a provider declares it for
that request only, so a request never names a tool it does not declare.

Some requests read a conversation without being one of its turns.
Each takes its operator state from one of two places:

- **A tool inquiry derives it from the stream, as the turn it belongs to does.**
  Its stream is the conversation's, followed by a config delta with the
  inquiry's assistant settings and by the question.
  When those settings leave system content and tools as the conversation has
  them, its `initial` and directives equal the turn's.
  Its request then starts with what the turn's requests sent, and reads the
  prompt cache they built.
- **A compaction summary, a title, and a turn summary supply it.** Each brings
  its own instructions and no tools, and shares no prefix with the turns.
  `initial` is the state the caller supplies, and the thread has no directives.
  An inquiry whose settings override system content supplies its state the same
  way.

Deciding *what* changed and *where* happens once in `jp_conversation`, while
deciding *how* to send it belongs to each provider.

Attached resources are part of the events: each `ChatRequest` holds the
resources attached with it ([RFD 065]).

### Leading conversation summaries

A compaction summary ([RFD 064]) replaces the turns it covers with a single
synthetic request and response, placing the config deltas from that range
directly after the summary.

When a summary covers the conversation from its first turn, that post-summary
directive is folded into `initial`.
Providers start from the operator state at the end of the summarized turns
instead of replaying individual changes from those turns.
Because a config delta is recorded before the first event of its turn, the
folded directive also includes any change recorded for the first turn kept after
the summary.

For an appending provider, folding into `initial` lets top-level request fields
catch up to the current config and drops previously removed system text.
Because a leading summary already rewrites the conversation from the first
message, replayed reasoning after the summary is invalidated regardless, and the
updated prefix is cached once.

Summaries starting at a later turn, and compactions that only strip reasoning or
tool calls, do not fold into `initial`.

### Delivery modes

A provider handles each operator-state kind in one of two modes.
There is no shared capability registry.
Each provider checks its own model and header gates.

#### Sending the current state

A provider calls `ThreadParts::current()` once, ignores directives, and sends
the final state at the top level of the request:

| Kind       | Sent as                                          |
| ---------- | ------------------------------------------------ |
| System     | `current().system` in the top-level system field |
| Tools      | `current().tools`                                |
| Parameters | `current().parameters` as request fields         |

All providers start in this mode, and providers whose APIs do not support
mid-conversation updates remain here.

#### Appending directives

An appending provider renders each directive at or after its anchor and before
the first response that follows the anchor, while keeping each request a
prefix-preserving extension of the previous one.
Four rules enforce that invariant:

1. **Choose the mode from stable inputs.** Decide per kind using only the model,
   model settings, and `initial`, never inspecting directives in the thread so a
   later change cannot alter earlier turns.
2. **Populate top-level fields from `initial`.** Reading from `current()` would
   rewrite the request prefix whenever config changes.
3. **Append every addition, removal, and changed definition.** Render each
   change without retracting or mutating earlier content, and express removals
   that lack a native wire format (such as removed system text) as text.
4. **Render directives causally.** Derive the wire output for a directive only
   from that directive, preceding states, and events up to its placement, so
   later directives and events never alter earlier output.

## Drawbacks

### Upfront boundary change

Every provider crosses the updated `ThreadParts` and tool boundary even though
none appends directives initially.

### Tools of a server that no longer runs

Disabling the last enabled tool of an MCP server stops JP from starting that
server, so its tools can no longer be resolved for the earlier positions that
offered them.
An appending provider then sends an earlier part of the request without those
tools, which rewrites the prefix once (see [Tool definition
reproducibility](#tool-definition-reproducibility)).

### Per-request derivation

Directives are recomputed from the conversation stream on every request.
The cost is linear in the number of config deltas, which is small compared to
rendering the events.

### Retained history in appended requests

An appending provider keeps earlier changes in its request, including removed
system text and the original unit order, until a leading summary folds state
into `initial` (see [Leading conversation
summaries](#leading-conversation-summaries)).
Each provider RFD weighs that trade-off separately.

## Alternatives

### Per-provider stream derivation

Letting each provider read per-event configs from the stream directly would
avoid changing `ThreadParts`.
Rejected because every adopting provider would reimplement config diffing and
anchoring independently.

### Wire-shaped directive blocks

Defining a directive enum around Anthropic's `content` blocks (such as `Text`,
`ToolAddition`, and `ToolRemoval`) would map directly to that provider.
Rejected because even within Anthropic, effort changes sit on the message rather
than inside `content`, so every new wire shape would force a boundary change.

### Typed per-parameter directives

Expressing parameter changes as typed variants (such as
`Effort(ReasoningEffort)`) would simplify matching.
Rejected because each newly appendable parameter would require a boundary
change.
Revisit if two parameter fields ever need distinct anchoring rules.

### Diff-only directives

Omitting `Directive::state` and carrying only added/removed lists plus a partial
parameter config was rejected because it loses unit order and cannot distinguish
cleared parameters from unchanged ones (see [Operator state and
directives](#operator-state-and-directives)).

### Falling back when a directive lacks a native format

Inspecting all directives for a kind and falling back to `current()` whenever
one lacks a native wire format was rejected for two reasons.
First, a later config change would remove messages already sent in earlier
turns, invalidating replayed reasoning on APIs that verify the prefix.
Second, system-text removal commonly lacks a native wire format, so falling back
would force prefix rewrites whenever system text is removed.

### Full configured tool catalogue

Passing providers every tool configured for the conversation, enabled or not,
with tool names per state, lets a provider declare all tools up front and switch
them by name.
Rejected for two reasons.
The definition of a disabled tool would reach the provider, which a user who
disabled the tool does not expect.
A single definition per tool also cannot express a tool whose definition changes
mid-conversation without rewriting the request prefix.

### Concrete tool definition type

Using `ToolDefinition` from `jp_tool` in the state types would remove the type
parameter `D`.
Rejected because `jp_conversation` would then depend on `jp_tool`, the crate
tool authors build against, an edge [RFD 149] keeps out of the conversation
crate.
Revisit if `jp_conversation` gains that dependency for another reason.

### Sending only the text appended to `assistant.system_prompt`

When the new prompt starts with the old one, a directive could add only the
remaining text.
A shared start does not prove an append: the stream records the merged prompt,
so a rewrite that keeps the opening words looks the same, and would leave the
old sentence in force with a fragment after it.
The rule is sound only when a paragraph break follows the old prompt, since the
new prompt then reads as the old one and a new paragraph.
Rejected as a rule of its own for one config field.
A list of prompt entries makes each appended text a unit without it (see
[Replacing the system prompt string with a list of
entries](#replacing-the-system-prompt-string-with-a-list-of-entries)).

### System content as stream events

Adding an `EventKind::SystemMessage` variant would make ordering intrinsic to
the stream.
Rejected because it duplicates config as a source of truth, changes the durable
on-disk format, and conflicts with `jp config set --conversation`.

### Replacing the system prompt string with a list of entries

Because `assistant.system_prompt` is a single unit, any edit to it produces a
full removal and addition, including an append.
Configuring the prompt as a list of entries, where a config file that appends
adds an entry, would make each appended text a unit of its own.
It requires a config migration and is a design of its own.

Until it lands, a config file that appends to the prompt makes an appending
provider send the whole prompt again.
That costs the prompt's tokens once more per append, not correctness: the old
prompt is the start of the new one.
The boundary of this RFD does not depend on it, because every provider starts by
sending the current state.

## Non-Goals

- **Provider appending implementations.** Each provider enables appending in its
  own RFD.
- **Mid-conversation model changes.** The model is not a request parameter, and
  prompt caches are scoped per model.
- **Single-request inputs.** A forced tool choice and a response schema are not
  operator state and produce no directives.
- **Attachments.** [RFD 065] keeps them out of the first user message.
- **Tool discovery.** A third enablement state (permitted, not offered until the
  model asks) is its own design.

## Risks and Open Questions

### Tool definition reproducibility

An appending provider sends each tool definition where the tool was offered, and
relies on resolving the same definition for that position on every later
request.
Tool definitions come from three sources:

| Source    | Definition lives in                                    | Same at an earlier position?                   |
| --------- | ------------------------------------------------------ | ---------------------------------------------- |
| `local`   | `ToolConfig`, durable in `base_config.json` and deltas | Yes                                            |
| `builtin` | `ToolConfig`, defaults from the JP binary              | Until a JP release changes it                  |
| `mcp`     | Fetched from the server each turn                      | While the server runs, and until it changes it |

Unrecorded definition changes (from a JP upgrade or an MCP server update) alter
the resolved definition at every earlier position, silently rewriting the prefix
of prior turns.
A server that JP no longer starts has the same effect: its tools drop out of the
earlier states that offered them.
Recording MCP tool definitions in the conversation when a tool is enabled would
prevent both for MCP tools, and is deferred to follow-up work (T-256gv0n).

### Anchoring under compaction

Compaction ([RFD 064]) preserves `ConfigDelta` entries in position without
opening a turn, so directives survive compaction (see [Leading conversation
summaries](#leading-conversation-summaries)).
The invariant to test is that repeated derivations without a new compaction
produce identical directives.

### Unit identity

System units are compared by text.
If the rendered text of a section ever depends on runtime state outside config,
every request will see a removal and an addition.

## Implementation Plan

### Phase 1: System and parameter directives

Add `SystemUnit`, `OperatorState`, `Directive`, `ThreadItem`, and
`ThreadParts::current()` in `jp_conversation`, and derive system and parameter
directives.
Move system-section rendering into `jp_conversation` so derivation reuses the
existing rendering order.
Update all providers to read `current()` while keeping wire requests
byte-identical.
Before switching providers, add regression tests pinning existing wire requests
for four cases: inserting a unit between two others, reordering via `position`,
setting and later clearing a parameter, and continuing a conversation across two
providers.
Pin the requests of a tool inquiry, a compaction summary, a title, and a turn
summary as well.
Independently mergeable.

### Phase 2: Tool definitions and tool directives

Resolve definitions for offered tools per position, derive tool directives, and
omit a tool from each state where its definition cannot be resolved.
Replace `ChatQuery::tools` with the definition of a forced tool that no state
offers, and update providers to send `current().tools` and that definition while
keeping wire requests byte-identical.
Depends on phase 1.

### Phase 3: Derivation tests

Add tests covering anchoring, a delta after the last event, collapsing
consecutive deltas, no-op and order-only deltas, and stability across compaction
and turn pruning.
Test a config change inside a summarized range under both a leading summary and
a mid-conversation summary.
Can land alongside either phase.

## References

- [Mid-conversation system messages and tool changes][anthropic-midconv]:
  mid-conversation system and tool updates on Anthropic
- [Prefix checks on thinking blocks][anthropic-prefix]: why prefix rewrites
  break preserved thinking on Claude models
- [Keep the prefix unchanged][openai-prefix]: what OpenAI counts as an edit
- [RFD 054]: config deltas positioned in the conversation stream
- [RFD 064]: compaction projection
- [RFD 065]: attachments recorded on the turn that attached them
- [RFD 076]: access grant revocation as a mid-conversation tool change
- [RFD 078]: tool config mutation as a mid-conversation tool change
- [RFD 081]: tool enablement state
- [RFD 149]: why `jp_conversation` does not depend on `jp_tool`

[RFD 054]: 054-split-conversation-config-and-events.md
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 076]: 076-tool-access-grants.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 081]: 081-decompose-tool-enable-into-state-and-allow_toggle.md
[RFD 149]: 149-shared-content-model.md
[RFD 152]: 152-anthropic-mid-conversation-directives.md
[anthropic-midconv]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
[anthropic-prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
[openai-prefix]: https://developers.openai.com/api/docs/guides/keep-prefix-unchanged
