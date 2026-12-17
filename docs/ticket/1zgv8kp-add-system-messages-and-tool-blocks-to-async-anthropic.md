# Add system messages and tool blocks to async-anthropic

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D71
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD D71, phase 1.

**Starts**: once the RFD is Accepted.
Needs nothing else.

**Not at the same time as** T-1xtdncy's fork change: both edit
`crates/contrib/async-anthropic/src/types.rs`.

- [ ] Add `MessageRole::System`
- [ ] Add `tool_addition` and `tool_removal` content blocks that name a tool
      with a `tool_reference`
- [ ] Add `defer_loading` to `Tool`
- [ ] Test that each serializes to the JSON Anthropic documents
