# Test every mergeable type against the associativity law

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=150
- **Label**: type=task
- **Parent**: T-23q7807

Add law tests for config merging next to the delta law tests in
`crates/jp_config/src/delta/law_tests.rs`: for three layers `a`, `b`, `c`,
merging in order and merging `b` and `c` first must resolve to the same config.

Cover `MergeableVec` under each merge function (`vec_with_strategy`,
`ordered_vec_with_strategy`, `canonical_vec_with_strategy`,
`replacing_vec_with_strategy` once it lands), `MergeableString`, `MergeableMap`,
and the array, string, and object shapes of `JsonValue`.
Each layer is parsed from TOML, as a config file would be.

This ticket lands the harness and the cases that already hold.
Each sibling ticket adds the case it fixes as its red test, so nothing merges
failing.

These cases fail today (merged in order vs. `b` and `c` first):

| Field                     | `a`, `b`, `c`                                                  | In order                                | `b`, `c` first                          |
| ------------------------- | -------------------------------------------------------------- | --------------------------------------- | --------------------------------------- |
| `mcp.*.arguments`         | `[mcp]`, prepend `[--config, work.toml]`, append `[--verbose]` | `[--config, work.toml, mcp, --verbose]` | `[mcp, --config, work.toml, --verbose]` |
| `mcp.*.variables`         | `{[X], dedup=true}`, `[Y]`, `[X]`                              | `[X, Y]`                                | `[X, Y, X]`                             |
| `editor.envs`             | `{[A], dedup=false}`, `[X]`, `[X]`                             | `[A, X, X]`                             | `[A, X]`                                |
| `assistant.system_prompt` | `"A"`, `"B"`, append `"C"`                                     | `"B\n\nC"`                              | `"A\n\nB\n\nC"`                         |
| `providers.mcp`           | `{a}`, replace `{b}`, `{c}`                                    | `[b, c]`                                | `[a, b, c]`                             |
| `template.values` array   | `[1]`, append `[2]`, append `[3]`                              | `[1, 2, 3]`                             | `[3]`                                   |
