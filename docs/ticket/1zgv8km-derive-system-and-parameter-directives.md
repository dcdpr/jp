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

**Starts**: after the `Tool Usage` section is reworded (the ticket under
T-1xt7t6v), since this phase keeps that section once a tool was enabled.

**Not at the same time as** RFD 065 phase 3 or RFD 105 phase 2: all three
rewrite `ThreadParts` and the request building of the eight providers.
This one goes first.

Add `SystemUnit`, `OperatorState`, `Directive`, `ThreadItem`, and
`ThreadParts::current()` to `jp_conversation`, and derive system and parameter
directives from the config deltas of the stream.
All eight providers send `current()`.

- [ ] Add the types and `current()`
- [ ] Derive system and parameter directives, anchored between events
- [ ] Keep the `Tool Usage` unit from the first position at which a tool is
      enabled
- [ ] Send `current()` from all eight providers
- [ ] Test anchoring, the collapse of consecutive deltas, deltas that change
      nothing, and a range a summary replaces

Done when every existing provider request test passes unchanged, apart from
conversations whose last tool was disabled.
