# `inherit = false` in a .jp.toml does not stop deeper ones

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: package=jp_config
- **Label**: type=bug

`docs/configuration.md` (Stopping The Chain) says a file setting `inherit =
false` stops every file later in the load order from merging on top of it.
The `.jp.toml` chain is part of that order, walked from the workspace root down
to the current directory, shallowest first.

`load_partial_at_path_recursive` (`crates/jp_config/src/util.rs`) merges every
`.jp.toml` in the chain without checking `inherit` between them, so a deeper
`.jp.toml` still merges on top of a shallower one that set `inherit = false`.
`load_partials_with_inheritance` only sees the chain's merged result, after the
deeper files are already in it.

Found by reading the code, and reproduced by the test below, which failed before
the fix.

## Fix

- Stop merging the chain at the first `.jp.toml` whose accumulated `inherit` is
  `false`, as `load_partials_with_inheritance` does for the outer layers.
- Test: a parent `.jp.toml` with `inherit = false` and a child `.jp.toml`
  setting `assistant.name`; the child's value does not apply.
