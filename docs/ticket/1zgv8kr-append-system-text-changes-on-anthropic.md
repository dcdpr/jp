# Append system text changes on Anthropic

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=152
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD 152, phase 3.

**Starts**: after RFD 105 phase 1, RFD 152 phases 1 and 2, and the test helper
that checks a request extends the previous one (the ticket under T-1xt7t6v).

Top-level `system` holds `initial.system`, and each later change is a `role:
system` message placed directly after the user message that precedes the first
response following the change.

- [ ] Take top-level `system` from `initial`
- [ ] Render added units, in the order of the directive's state, and the removal
      notices for removed units
- [ ] Treat removing one untagged, untitled unit while adding another as a
      replacement, and test both editing and appending to
      `assistant.system_prompt` (each sends the replacement notice followed by
      the full new prompt)
- [ ] Build each removal sentence from its directive and the state before it,
      and test that a section reusing a tag later leaves the sentence as sent
- [ ] Give each flagged model its removal wording in the model override table:
      the emptied wording for Haiku 5.5, and the stated wording for every other
      flagged model
- [ ] Use the wording of the model that answers the turn a sentence is placed
      in, and test that a later model switch leaves the sentence as sent
- [ ] Place messages on the messages as sent, and merge those that land on one
      user message
- [ ] Place a change recorded after tool results (RFD 078) directly after the
      message that carries them, and test it with a stream that ends on such a
      delta
- [ ] Test with the helper of T-1zgv8kt that the request of a tool inquiry
      extends the request of the turn it belongs to, in a conversation with an
      appended system change, when the inquiry overrides no system content
- [ ] Record a rejection in a request that holds a system message with text, and
      assert that the repair keeps the reasoning before the block the error
      names; the repair itself does not change
- [ ] Correct the doc comment of `prefix_mismatch_patches`, which says that
      every thinking block has to be stripped when a request holds a system
      message
- [ ] Change `a_system_prompt_change_is_a_difference`
      (`request_extension_tests.rs`) to assert that the two requests extend each
      other; its comment still names this RFD by its draft id
- [x] Measure the cache read of the request after a system message that ended
      the previous one

Done when the scenario of `test_prefix_mismatch_after_a_system_prompt_change`,
with the change made through a config delta, extends its first request and keeps
the thinking from both answers.

W-0syy232 holds the requests that tested this phase: the prompt cache
(W-0syy232#a-system-message-that-ends-a-request), the sentences
(W-0syy232#removal-sentences), and the position in a rejection
(W-0syy232#the-position-in-a-rejection).
