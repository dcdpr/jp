# Remove the Tool Usage section from the system prompt

- **Status**: Done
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
section to the system prompt when at least one tool is enabled, and omits it
otherwise.
Disabling the last tool of a conversation therefore removes text from the system
prompt.

Remove the section.
The system content JP builds for a request (`build_thread`) then holds only
`assistant.system_prompt` and the configured sections and instructions.
A provider may still add text of its own: the ACP route appends a note on the
`mcp__jp__` tool prefix while it advertises tools, so `-U` changes the system
prompt on that route (T-1va4c21).

To restore this guidance, declare it under `assistant.instructions`.
New conversations pick it up from the config files.
Existing conversations keep their stored instructions, so apply it once with `jp
query --cfg @file.toml`, which appends the instruction and records it in the
conversation.

Removing the section changes the system prompt of running conversations once.

- [x] Remove the section, and the `has_tools` parameter from `build_sections`
      and `build_thread`
- [x] Test that `build_sections` returns only the configured sections
- [x] Remove the section's rule from RFD 105 and T-1zgv8km

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T15:12:33Z

This ticket was originally filed to reword the section so it applies even
without tools.
On 2026-12-08 the decision changed: the section is removed, and JP adds no
section of its own to a conversation's system prompt.
The title, description, and checklist were rewritten to match.

- Removed the `has_tools` parameter from `build_sections` and `build_thread`,
  which existed only for this section.
- No test asserted the section's text, and no provider fixture under
  `crates/jp_llm/tests/fixtures` contains it.
  `crates/jp_cli/src/cmd/query/thread_tests.rs` verifies that `build_sections`
  returns only the configured sections, sorted by `position`.
  That test moves with `build_sections` when T-1zgv8km moves it to
  `jp_conversation`.
- Removed the rule from RFD 105 that kept the section once a tool was enabled,
  so phase 1 is byte-identical without exception.
  Removed the matching checklist item from T-1zgv8km.
- T-1z1prh1: the instruction that triggered the empty `describe_tools` call is
  gone.
  Its question about whether `describe_tools` should be sent when it is the only
  tool stays open.
