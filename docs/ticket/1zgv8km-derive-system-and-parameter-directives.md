# Derive system and parameter directives

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: type=task
- **Parent**: T-1zgtyw5

RFD 105, phase 1, with its part of phase 3's tests.

**Starts**: once RFD 105 is Accepted.
The two things it waited for are on `main`: the `Tool Usage` section is removed
(T-1zgv8kv), and attachments are recorded on the turn (T-24t2b2p), so
`ThreadParts` holds no attachments.

**Not at the same time as** RFD 105 phase 2 (T-1zgv8kn) or #1473: each rewrites
`ThreadParts` or the request building of the eight providers.

Add `SystemUnit`, `OperatorState`, `Directive`, `ThreadItem`, and
`ThreadParts::current()` to `jp_conversation`, and derive system and parameter
directives from the config deltas of the stream.
All eight providers send `current()`.

Points of the RFD that are easy to get wrong:

- **A directive carries the state it leads to**, not only what changed.
  The added and removed units do not say where a unit sits among the others, and
  a partial config cannot say that a parameter was cleared.

- **An event keeps its config.** `ThreadItem::Event` holds a
  `ConversationEventWithConfig`.
  `anthropic::convert_events` reads each event's model and aliases from it to
  decide whether its reasoning can be sent back.

- **One function builds the system content.** `build_sections`
  (`crates/jp_cli/src/cmd/query/thread.rs`) moves to `jp_conversation`, so the
  state at each position and today's system content cannot drift apart.
  It sorts by `position`, so a change can insert a unit between two others or
  reorder units without changing any text.

- **A change of order alone is not a directive.** `current()` still holds the
  units in the order of the config at the end of the stream, so the requests of
  today do not change.

- **A delta can follow the last event.** A tool that changes the config inside a
  turn (RFD 078) records its delta after the tool results, with no event after
  it.
  Those deltas form a directive at the end of the thread, and `current()`
  includes them.

- **Not every request is a turn.** A tool inquiry derives its state from the
  stream as its turn does (`LlmInquiryBackend::build_query`), so both send the
  same system content and tools and share the prompt cache.
  A compaction summary, a title, and a turn summary supply their own state:
  their own instructions and no tools.

- [ ] Pin today's requests, before the providers move, for: a unit inserted
      between two others, a change of `position` alone, a parameter that is set
      and later cleared, and a conversation with turns from two providers

- [ ] Pin today's requests of a tool inquiry, a compaction summary, a title, and
      a turn summary, before the providers move

- [ ] Add the types and `current()`

- [ ] Move `build_sections` to `jp_conversation`

- [ ] Derive system and parameter directives, anchored between events, each with
      its resulting state

- [ ] Derive any edit to `assistant.system_prompt` as a removal and an addition
      of the whole prompt, including an append, and test it

- [ ] Derive the deltas after the last event as a directive at the end of the
      thread

- [ ] Derive no directive for a delta that only reorders units

- [ ] Fold the directive that directly follows a summary opening the
      conversation into `initial`

- [ ] Send `current()` from all eight providers

- [ ] Test anchoring, a delta after the last event, the collapse of consecutive
      deltas, deltas that change nothing or only the order of units, and a
      config change inside a summarized range, under a summary that opens the
      conversation and under one that starts later

Done when every existing provider request test passes unchanged.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T17:35:21Z

T-1zgv8kv removed the `Tool Usage` section instead of rewording it, so this
phase has no section to keep.
The checklist item for it and the exception under "Done when" are removed from
the description, and RFD 105 is updated to match.

`build_sections` takes only the `AssistantConfig`: the `has_tools` parameter
existed for that section alone.
