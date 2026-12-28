# Tool Concurrency Limits

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-03
- **Label**: tracking-rfd=129
- **Label**: type=tracking

Tracking ticket for [RFD 129].

## Implementation plan

- **Add tool-level concurrency limits**: Adds `concurrency` to `ToolConfig` with
  its accessor, validation (one limit per key, no key listed twice), and tests,
  plus Host scheduling in `ToolCoordinator::release` and the step handler.
  The value is a number, a key, a `{ key, limit }` table, or a list of keys and
  tables.
  `fan_out.concurrency` stays for now.
  Coordinator tests cover order and limit within a key, parallel keys, calls
  with several keys, a parked call holding back a later call on a free key,
  entries with a limit of `0` not holding back later calls, questions keeping
  the slot, failures releasing the next call, cancellation of parked calls,
  fan-out operations counting against the tool's key, and restart order.
- **Remove fan_out.concurrency**: Removes `concurrency` from `FanOutConfig` and
  `FanOut`, strips the server `Gate` down to the `stop` check, and adds the
  `on_error = "stop"` validation (config error with an unbounded limit).
  Updates the tests and schema snapshot that use it and closes ticket `0ya5qnf`.
  Converts every definition that sets `fan_out.concurrency` to the tool-level
  setting in the same change, because the config parser rejects unknown
  `fan_out` fields: the `fs`, `github`, `review`, `ticket`, `web`, and `wiki`
  tools in `.jp/mcp/tools/`, and the definitions shipped by `jp-review`,
  `jp-ticket`, and `jp-wiki`.
  Records failures that happen before execution in the `Gate` before the
  operation is settled, with a regression test in which the first operation has
  invalid arguments and the valid second operation must not run.
  Migrates `fan_out.concurrency` in stored conversations, with a fixture and
  tests that resume a conversation whose stored tool sets a limit with and
  without `on_error = "stop"`.
  Depends on phase 1.
- **Declare concurrency in plugin tools**: Sets the plugin keys listed below on
  the writing tools in the definitions shipped by `jp-rfd`, `jp-review`,
  `jp-ticket`, and `jp-wiki`, and in this repository's copies of those
  definitions.
  Extends the definition tests that compare `fan_out` between the shipped
  definitions and those copies to compare `concurrency` too.
  Depends on phase 2.
- **Declare concurrency in this repository's tools**: Sets the repository keys
  listed below on the remaining tools in `.jp/mcp/tools/`.
  Depends on phase 3.

## Plugin keys

Tools that only read (`list`, `show`, and `review_diff`) stay unset.

- **`rfd`**: `rfd_abandon`, `rfd_extend`, `rfd_require`, `rfd_supersede`
- **`rfd`, `ticket`**: `rfd_draft`, `rfd_promote`, `rfd_rename`, `rfd_renumber`,
  which also write tickets
- **`ticket`**: `ticket_comment`, `ticket_create`, `ticket_edit`, `ticket_move`
- **`wiki`, `rfd`, `ticket`**: `wiki_create`, `wiki_edit`.
  Retitling a page rewrites links in RFDs and tickets, and both tools check the
  page's references to them.
- **`review`, `workspace`, `rfd`, `ticket`, `wiki`**: `review_apply`,
  `review_comment`, `review_move`, `review_propose`, `review_reply`,
  `review_start`.
  A review can cover any file, and these tools edit the reviewed files, snapshot
  them, or take line numbers in them.

## Repository keys

The content keys are `workspace`, `rfd`, `ticket`, and `wiki`.
A tool that can read or write any file lists all four.

- **`workspace`**: `code_rename`, `cargo_expand`, `cargo_format`,
  `cargo_install_tools`, `cargo_update`, `swift_check`, `swift_format`,
  `swift_test`, `swift_test_ui`
- **All content keys**: `fs_create_file`, `fs_delete_file`, `fs_modify_file`,
  `fs_move_file`, `markdown_format`, `cargo_check`, `cargo_test`.
  `cargo_check` runs `jp wiki check`, and `cargo_test` runs
  `jp_wiki_passes_check`, which reads the wiki, RFDs, and tickets.
  Once T-1bxk579 removes that test, `cargo_test` should only need `workspace`.
  Check then which tests still read live documents.
  Two known ones don't need the other keys:
  `the_default_templates_are_the_ones_jp_uses` compares the RFD templates, and
  `jp_site_is_synced` checks that the starter pages exist.
  The `rfd_*`, `ticket_*`, and `wiki_*` tools don't edit the templates or remove
  those pages, and the tools that can, such as `fs_modify_file`, hold
  `workspace`.
- **All content keys and `git`**: `git_add_intent`, `git_rebase`, `git_resolve`,
  `git_stage_patch`, `git_stage_patch_lines`, which use both the working tree
  and the index
- **`git`**: `git_commit`, `git_unstage`, which only use the index
- **`github_review`**: `github_pr_review_add_comment`,
  `github_pr_review_add_reply`.
  Both create the pending review when there is none, so two first calls in one
  batch could each try to create it.

[RFD 129]: ../rfd/129-tool-concurrency-limits.md
