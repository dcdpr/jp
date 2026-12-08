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
The system prompt of a conversation then holds `assistant.system_prompt` and the
sections and instructions of the config, and nothing JP adds on its own.
A config that wants this guidance declares it under `assistant.instructions`.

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
