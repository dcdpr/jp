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
The system content JP builds for a request (`build_thread`) then holds
`assistant.system_prompt` and the sections and instructions of the config, and
nothing else.
A provider may still add text of its own: the ACP route appends a note on the
`mcp__jp__` tool prefix while it advertises tools, so `-U` changes the system
prompt on that route (T-1va4c21).

A config that wants this guidance declares it under `assistant.instructions`.
New conversations take it from the config files.
An existing conversation keeps its stored instructions, so apply it there once
with `jp query --cfg @file.toml`, which appends it and records it in the
conversation.

Removing the section changes the system prompt of running conversations once.

- [x] Remove the section, and the `has_tools` parameter of `build_sections` and
      `build_thread`
- [x] Pin that `build_sections` returns only the configured sections
- [x] Remove the section's rule from RFD 105 and T-1zgv8km

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T15:12:33Z

Filed to reword the section so that it holds without tools.
On 2026-12-08 the decision changed: the section is removed, and JP adds no
section of its own to the system prompt of a conversation.
The title, description, and checklist were rewritten to match.

- `build_sections` and `build_thread` lost their `has_tools` parameter, which
  existed only for this section.
- No test pinned the section's text, and no provider fixture under
  `crates/jp_llm/tests/fixtures` holds it.
  `crates/jp_cli/src/cmd/query/thread_tests.rs` pins that `build_sections`
  returns only the configured sections, sorted by `position`.
  The test moves with `build_sections` when T-1zgv8km takes it to
  `jp_conversation`.
- RFD 105 lost the rule that kept the section once a tool was enabled, and its
  phase 1 is byte-identical without exception.
  T-1zgv8km lost the matching checklist item.
- T-1z1prh1: the instruction that led to the empty `describe_tools` call is
  gone.
  Its question about `describe_tools` as the only tool stays open.
