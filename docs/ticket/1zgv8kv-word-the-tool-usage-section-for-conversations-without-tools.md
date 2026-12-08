# Word the Tool Usage section for conversations without tools

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: relevant-rfd=105
- **Label**: type=task
- **Parent**: T-1xt7t6v

**Starts**: now.
RFD 105 phase 1 builds on it.

`build_sections` (`crates/jp_cli/src/cmd/query/thread.rs`) adds a `Tool Usage`
section to the system prompt when at least one tool is enabled, and leaves it
out otherwise.
Disabling the last tool of a conversation therefore removes text from the system
prompt.

Reword the section so that it holds whether or not a tool is offered, for
example by opening with "If you have tools available".
The section is still added only when a conversation has tools; RFD 105 phase 1
keeps it once it was added.

The new wording changes the system prompt of running conversations once.

- [ ] Reword the section's description and items
- [ ] Update the tests that pin the old text
