# Make config delta writers state the merge they rely on

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=150
- **Label**: type=bug
- **Parent**: T-23q7807

A config delta has to fold back to the value it records regardless of the
field's default strategy or the stream's sticky `dedup`.
Two writers relied on defaults instead of stating them:

- `delta_mergeable_vec` wrote an appended tail as a plain list "so merging
  appends it".
  Under a field that defaults to `replace`, folding the tail drops the prefix.
  PR #1464 first worked around this with `delta_opt_replacing_vec`.
- The replace branch and `delta_opt_replacing_vec` wrote `dedup: None`, so an
  earlier delta's `dedup = true` removed duplicates the recorded list meant to
  keep (review comment on PR #1464, `delta.rs:182-185`).

`delta_mergeable_vec` writes the tail with `strategy = "append"`, and writes a
replacement with `dedup = false` when the list repeats an element.
A replacement without repeats leaves `dedup` unstated: a resolved list without
duplicates folds the same under either setting, and stating `false` on every
replacement would turn the sticky setting off for lists such as
`conversation.attachments`, which deduplicate later layers by default.
`delta_opt_replacing_vec` is removed; `providers.mcp.*.arguments` uses
`delta_opt_mergeable_vec` like every other list.

- [x] `assert_argument_delta_folds_back` (`providers/mcp_tests.rs`) passes for
      appended, removed, and repeated arguments.
- [x] `a_repeated_argument_delta_survives_an_earlier_dedup` folds `["mcp",
      "--include", "a", "--include", "b"]` onto a list stating `dedup = true`
      and keeps both flags.
- [x] An unchanged list still has an empty delta (`unchanged_vec_has_no_delta`,
      `an_unchanged_argument_list_has_no_delta`).
