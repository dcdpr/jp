# JsonValue merges drop an earlier annotated value

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=150
- **Label**: type=bug
- **Parent**: T-23q7807

A `JsonValue` field (tool options, plugin options, `template.values`) loses data
when an annotated value merges onto another annotated value.
Merging these two layers on their own:

```toml
[template.values]
list = { value = [2], strategy = "append" }
```

```toml
[template.values]
list = { value = [3], strategy = "append" }
```

resolves `list` to `[3]`, not `[2, 3]`.
Strings behave the same: appending `"y"` onto an appended `"x"` gives `"y"`.
This happens even when merging in order, whenever no lower layer set a plain
value for the key.

`merge_as_vec` and `merge_as_string` in
`crates/jp_config/src/types/json_value.rs` read the base only when it is a bare
array or string (`json_value.rs:191-196`, `:215`).
An annotated base (`{ value, strategy }`) is treated as empty, and the earlier
value is discarded.

Read an annotated base through `MergeableVec` / `PartialMergeableString`, the
way `next` already is.
Add the `template.values` row of the associativity table as the red test, plus
an in-order test for the two-append case above.
