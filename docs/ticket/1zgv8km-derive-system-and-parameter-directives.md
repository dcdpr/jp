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

**Starts**: after the `Tool Usage` section is reworded (T-1zgv8kv), since this
phase keeps that section once a tool was enabled.

**Not at the same time as** RFD 065 phase 3 or RFD 105 phase 2: all three
rewrite `ThreadParts` and the request building of the eight providers.
This one goes first.

Add `SystemUnit`, `OperatorState`, `Directive`, `ThreadItem`, and
`ThreadParts::current()` to `jp_conversation`, and derive system and parameter
directives from the config deltas of the stream.
All eight providers send `current()`.

Three points of the RFD that are easy to get wrong:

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

- [ ] Pin today's requests, before the providers move, for: a unit inserted
      between two others, a change of `position` alone, a parameter that is set
      and later cleared, and a conversation with turns from two providers

- [ ] Add the types and `current()`

- [ ] Move `build_sections` to `jp_conversation`

- [ ] Derive system and parameter directives, anchored between events, each with
      its resulting state

- [ ] Keep the `Tool Usage` unit from the first position at which a tool is
      enabled

- [ ] Fold the directive that directly follows a summary opening the
      conversation into `initial`

- [ ] Send `current()` from all eight providers

- [ ] Test anchoring, the collapse of consecutive deltas, deltas that change
      nothing, and a config change inside a summarized range, under a summary
      that opens the conversation and under one that starts later

Done when every existing provider request test passes unchanged, apart from
conversations whose last tool was disabled.
