# String and map merges drop an earlier replace

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=151
- **Label**: type=bug
- **Parent**: T-23q7807

A `replace` followed by an `append` should stay a `replace` of the combined
value, so the pair means the same thing wherever it lands.
`vec_with_strategy` does this (`internal/merge/vec.rs:85-89`); the string and
map merges do not.

- `string_with_strategy` takes the later value's strategy
  (`internal/merge/string.rs:91-97`).
  For `assistant.system_prompt` layers `"A"`, `"B"`, and `{ value = "C",
  strategy = "append" }`, merging in order gives `"B\n\nC"`, while merging the
  last two first gives `"A\n\nB\n\nC"`.
- `map_with_strategy` takes the later value's shape and strategy
  (`internal/merge/map.rs:64-72`).
  For `providers.mcp` layers `{a}`, `{ strategy = "replace", value = {b} }`, and
  `{c}`, merging in order gives `[b, c]`, while merging the last two first gives
  `[a, b, c]`.

Keep `replace` when the earlier value replaces, as the vec merge does.
Add both rows of the associativity table as red tests.
