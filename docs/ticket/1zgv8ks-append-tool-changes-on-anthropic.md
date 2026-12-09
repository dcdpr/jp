# Append tool changes on Anthropic

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=D71
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD D71, phase 4.

**Starts**: after RFD 105 phase 2 and RFD D71 phase 3.

The `tools` array is the catalogue, with every tool outside `initial.tools`
deferred, and each later change is a `tool_addition` or `tool_removal` block.

- [ ] Measure `cache_read_input_tokens` across the first tool change of a
      conversation whose catalogue tools are all enabled, and decide on a
      deferred placeholder tool
- [ ] Record a request with a deferred tool inserted between two others
- [ ] Build the catalogue array, and move the cache breakpoint to the last tool
      that is not deferred
- [ ] Render tool directives as blocks in the directive's system message
- [ ] Send the current state for tools in a conversation that starts with none
      enabled
- [ ] Declare a tool that joins the catalogue later with `defer_loading: true`
- [ ] Add `inline-tools-2026-09-15` to the betas of each request that depends on
      it, as `block_binding::require_beta` does for its header
- [ ] Let the helper of T-1zgv8kt accept a deferred tool that no message refers
      to

Done when the scenario of `test_prefix_mismatch_after_a_tool_is_added`, with the
tool enabled through a config delta, extends its first request and keeps both
answers' thinking.
