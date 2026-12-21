# Append tool changes on Anthropic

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

RFD 152, phase 4.

**Starts**: after RFD 105 phase 2 and RFD 152 phase 3.

Top-level `tools` holds the tools of `initial.tools` and never changes.
Each later change is a block in the directive's system message, and a tool's
definition travels in the block that first offers it.

- [ ] Take top-level `tools` from `initial`, and send none for a conversation
      that starts without a tool
- [ ] Render a tool that is offered for the first time, or whose definition
      changed, as a `tool_addition` block that carries the definition
- [ ] Render a tool that is offered again with the definition it was last sent
      with as a `tool_addition` block that names it, and `tools_withdrawn` as
      `tool_removal` blocks that name the tool
- [ ] Say in a code comment that Anthropic documents naming a tool only for one
      that `tools` declares, and that a recorded test pins it for a tool defined
      in a message
- [ ] Add `inline-tools-2026-09-15` to the betas of each request that carries a
      tool block, as `block_binding::require_beta` does for its header
- [ ] Record a tool that is defined in a message, withdrawn, and offered again
      by name
- [ ] Record an offered tool whose definition changes, for a tool in `tools` and
      for one defined in a message
- [ ] Record a conversation that starts without a tool and enables one
- [ ] Test that the definition of a tool that was never enabled is in no request
- [ ] Change `an_enabled_tool_is_a_difference` (`request_extension_tests.rs`) to
      assert that the two requests extend each other, and rewrite its comment,
      which still describes declaring deferred tools and names this RFD by its
      draft id

Done when the scenario of `test_prefix_mismatch_after_a_tool_is_added`, with the
tool enabled through a config delta, extends its first request and keeps the
thinking from both answers.

W-0syy232 holds the requests that tested these forms
(W-0syy232#tools-defined-in-a-message) and what they cost in the prompt cache
(W-0syy232#the-prompt-cache).
