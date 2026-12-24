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
All providers initially send the final state, so existing wire requests stay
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

`jp_conversation` derives directives at request time from `ConfigDelta` entries
in the conversation stream without changing the on-disk conversation format.
Deciding *what* changed and *where* happens once in `jp_conversation`.
Each provider decides *how* to send it, either by sending the final resolved
state or by appending directives in place.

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
A delta that produces no state change, or only reorders system units, emits no
directive (see [System units](#system-units)).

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
    /// Tag for this unit. Appending providers use it to identify a removed
    /// unit.
    pub tag: Option<String>,
    /// Title for this unit. Identifies a removed unit when `tag` is unset.
    pub title: Option<String>,
    /// Rendered text sent to the model, and the equality key for diffing.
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
An appending provider sends the whole prompt again after an append (see
[Replacing the system prompt string with a list of
entries](#replacing-the-system-prompt-string-with-a-list-of-entries)).

Units are ordered with `assistant.system_prompt` first, followed by sections and
instructions sorted by `position`.
`position` determines two things: the order of the units in a full state
(`initial` and `current()`), and the order of the units that one directive adds.

A config change that only reorders existing units is not a directive.
A provider that sends the current state renders the updated order.
An appending provider sends nothing.
Units already sent stay in place, and a unit added later follows them regardless
of its `position`.

### Operator state and directives

```rust
/// Operator-level state at one position in the stream.
///
/// `D` is the tool definition type; derivation only compares values of `D` for
/// equality.
pub struct OperatorState<D> {
    /// System content units in render order.
    pub system: Vec<SystemUnit>,
    /// Offered tools keyed by name, preserving `conversation.tools` order.
    pub tools: IndexMap<String, D>,
    /// Resolved request parameters; cleared fields are unset.
    pub parameters: ParametersConfig,
}

/// Change in operator state at one stream position.
pub struct Directive<D> {
    /// Resulting operator state from this position onward.
    pub state: OperatorState<D>,
    /// Units added to `state.system`, in render order.
    pub system_added: Vec<SystemUnit>,
    /// Units removed from the preceding `system`, in their prior render order.
    pub system_removed: Vec<SystemUnit>,
    /// Names of tools added to `state.tools`.
    pub tools_offered: Vec<String>,
    /// Names of tools removed from the preceding `tools`.
    pub tools_withdrawn: Vec<String>,
    /// Names of tools present in both states whose definition changed.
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
    /// Operator state at the first event, or after the summarized turns when a
    /// leading summary opens the conversation.
    pub initial: OperatorState<D>,
    /// Provider-visible events with directives anchored between them.
    pub items: Vec<ThreadItem<D>>,
}

pub enum ThreadItem<D> {
    /// Event paired with the config active when it was recorded.
    Event(ConversationEventWithConfig),
    /// Operator-state change applying to responses after this position.
    Directive(Directive<D>),
}

impl<D> ThreadParts<D> {
    /// Operator state at the end of the stream.
    ///
    /// Matches `state` on the last directive (or `initial` when there are no
    /// directives), with `system` ordered by the final config.
    pub fn current(&self) -> &OperatorState<D>;
}
```

Each event retains the config active when it was recorded because providers read
non-operator fields from it.
For example, the Anthropic provider checks the model on each event to decide
whether replayed reasoning is valid when continuing a conversation from another
provider.

#### Tool resolution

Providers read tools from `OperatorState::tools`, and `ChatQuery::tools` is
removed.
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

If a tool definition cannot be resolved at a position (for example, due to an
invalid schema or a stopped MCP server), JP logs a warning and omits the tool
from that state.
A failure at one position does not hide the tool later.
The tool is offered from the first position where its definition resolves.

JP starts only the MCP servers required by tools offered at the end of the
stream, and starts no server solely to resolve an earlier state.
As a result, `current()` holds the same active tools as a non-appending request.
An earlier state omits the tools of a server that no longer runs (see [Tool
definition reproducibility](#tool-definition-reproducibility)).

A forced tool choice can target a disabled tool (unless it is locked off) that
no `OperatorState` offers.
That tool definition belongs only to the single request forcing the tool, not to
any stream state.
`ChatQuery` carries it in a dedicated field so providers declare it for that
request only.

#### Non-turn requests

Some requests read a conversation without being one of its turns.

A tool inquiry derives its state from the stream in the same way as the turn it
belongs to.
It clones the conversation stream, appends a config delta with the assistant
settings for the inquiry, and appends the inquiry prompt.
When those settings leave system content and tools unchanged, `initial` and the
directives match the turn, so the inquiry shares a prefix with the turn and
reads its prompt cache.

A compaction summary, a title, and a turn summary supply their own operator
state.
Each brings its own instructions and no tools, and shares no prefix with the
turns, so `initial` is the caller-supplied state and the thread has no
directives.
An inquiry whose settings override system content supplies its state the same
way.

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

When the last enabled tool of an MCP server is disabled, JP stops starting that
server, so earlier states can no longer resolve its tools and an appending
provider rewrites the prefix once (see [Tool definition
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
tool authors build against, a dependency [RFD 149] keeps out of
`jp_conversation`.
Revisit if `jp_conversation` gains that dependency for another reason.

### Sending only the text appended to `assistant.system_prompt`

When the new prompt starts with the old prompt, a directive could emit only the
suffix.
Because the stream records the merged string, a rewrite that keeps the opening
words looks identical to an append and would leave the old sentence in force
followed by a fragment.
Restricting the rule to paragraph boundaries would make it sound, but it is a
special case for one config field.
Replacing the prompt string with a list of entries handles appends without a
prefix heuristic (see [Replacing the system prompt string with a list of
entries](#replacing-the-system-prompt-string-with-a-list-of-entries)).

### System content as stream events

Adding an `EventKind::SystemMessage` variant would make ordering intrinsic to
the stream.
Rejected because it duplicates config as a source of truth, changes the durable
on-disk format, and conflicts with `jp config set --conversation`.

### Replacing the system prompt string with a list of entries

Configuring `assistant.system_prompt` as a list of entries would make each
appended fragment its own unit, avoiding resending the full prompt on an append.
That change requires a config migration and is a separate design.
Until it lands, appending to the prompt duplicates its tokens once per append
without affecting correctness, and nothing in this boundary depends on it.

## Non-Goals

- **Provider appending implementations.** Each provider enables appending in its
  own RFD.
- **Mid-conversation model changes.** The model is not a request parameter, and
  prompt caches are scoped per model.
- **Single-request inputs.** A forced tool choice and a response schema are not
  operator state and produce no directives.
- **Attachments.** Attached resources live on each `ChatRequest` ([RFD 065]), so
  they are not operator state and stay out of the first user message.
- **Tool discovery.** A third enablement state (permitted, not offered until the
  model asks) is its own design.

## Risks and Open Questions

### Tool definition reproducibility

An appending provider sends each tool definition where the tool was offered, and
relies on resolving the same definition for that position on every later
request.
Tool definitions come from three sources:

| Source    | Definition lives in                                    | Same at an earlier position?                          |
| --------- | ------------------------------------------------------ | ----------------------------------------------------- |
| `local`   | `ToolConfig`, durable in `base_config.json` and deltas | Yes                                                   |
| `builtin` | `ToolConfig`, defaults from the JP binary              | Until a JP release changes it                         |
| `mcp`     | Fetched from the server each turn                      | While the server runs and its definition is unchanged |

Unrecorded definition changes (from a JP upgrade or an MCP server update) alter
the resolved definition at every earlier position, silently rewriting the prefix
of prior turns.
Stopping an MCP server has the same effect because its tools drop out of earlier
states.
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
