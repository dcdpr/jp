# Make config merging associative

- **Status**: In Progress
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: tracking-rfd=150
- **Label**: type=tracking

Merging two config partials must give the same result as applying them one after
the other:

```text
merge(a, merge(b, c)) == merge(merge(a, b), c)
```

RFD 150 ("Config Merging Is Associative") records this as the rule for every
path that merges partials: config files, `extends` trees, `--cfg`, key-value
assignments, conversation config deltas, and the contents of `JsonValue` fields.
Today's code breaks it in several places; the children below each fix one.

The problem surfaced in PR #1464, which flips `providers.mcp.*.arguments` to
merge by replacement.
Append is the one default under which losing a list's strategy costs nothing, so
these bugs stayed hidden until a field defaulted to something else.

Every child keeps these properties, which earlier fixes (#1103, #1104, #1324)
established:

- A plain query on an unchanged conversation records no config delta.
  Strategies are stamped on authored input only, never on `ToPartial` output,
  because `turn_config_delta` compares two `ToPartial` partials.
- `MergeableVec::is_empty` counts merge metadata, so a stamped wrapper with no
  items reads as a change.
- These tests stay green:
  `plain_query_records_no_delta_for_unsorted_prompt_sections` and
  `plain_query_records_no_delta_for_repeated_prompt_sections` (`jp_cli`,
  `cmd/query/config_tests.rs`), `unchanged_vec_has_no_delta` and
  `an_unchanged_list_that_repeats_has_an_empty_delta` (`jp_config`, `delta/`).

Done when every child is closed and the associativity law tests cover every
mergeable type.
