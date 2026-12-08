# Append system text changes on Anthropic

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=D31
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD D31, phase 3.

**Starts**: after RFD 105 phase 1, RFD D31 phases 1 and 2, and the test helper
that checks a request extends the previous one (the ticket under T-1xt7t6v).

Top-level `system` holds `initial.system`, and each later change is a `role:
system` message placed after the first user message at or after the change.

- [ ] Take top-level `system` from `initial`
- [ ] Render added units, in the order of the directive's state, and the
      sentences for removed units; a change of order alone sends nothing
- [ ] Build each removal sentence from its directive and the state before it,
      and test that a section reusing a tag later leaves the sentence as sent
- [ ] Place messages on the messages as sent, and merge those that land on one
      user message
- [ ] Omit every thinking block in the repair when the rejected request holds
      system messages
- [ ] Measure the cache read of the request after a system message that ended
      the previous one (anthropics/anthropic-sdk-python#2080)

Done when the scenario of `test_prefix_mismatch_after_a_system_prompt_change`,
with the change made through a config delta, extends its first request and keeps
both answers' thinking.
