# `config set` with `+=` records only the appended elements

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=150
- **Label**: type=bug
- **Parent**: T-23q7807

`jp config set` applies its assignments to an empty partial
(`build_partial_from_cfg_args`, `crates/jp_cli/src/config_pipeline.rs`).
For `providers.mcp.bookworm.arguments+=--verbose`, `try_some_mergeable_vec` put
the operand in a plain list, so the append intent was lost.
`override_to_record` then stored that plain list as the conversation's delta,
and `config set` reported success.
Once `arguments` defaults to `replace` (PR #1464), the conversation resolved to
`["--verbose"]` instead of `["mcp", "--verbose"]`.

`+=` onto a whole list the partial does not hold yet stores `{ value, strategy =
"append" }`.

- [x] `set_in_conversation_appends_to_mcp_arguments`
      (`cmd/config/set_tests.rs`): a conversation with `arguments = ["mcp"]`
      resolves to `["mcp", "--verbose"]` after `config set` with `+=`.
- [x] `an_append_onto_an_absent_list_keeps_appending_when_layered`
      (`lib/list_strategy_tests.rs`).

The file target (`set_in_file`) has a separate, older problem: `merge_delta`
writes the delta's list over the file's own list rather than appending to it,
with or without this change.
Filed as T-23qt6qn.
