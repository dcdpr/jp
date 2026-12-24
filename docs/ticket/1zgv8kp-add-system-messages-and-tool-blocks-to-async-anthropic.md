# Add system messages and tool blocks to async-anthropic

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=152
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD 152, phase 1.

**Starts**: once the RFD is Accepted.
Needs nothing else.

- [ ] Add `MessageRole::System`
- [ ] Add a `tool_addition` content block that carries a tool's definition
      (`tool_definition`) or names a tool (`tool_reference`)
- [ ] Add a `tool_removal` content block that names a tool (`tool_reference`)
- [ ] Test that each serializes to the JSON Anthropic documents
