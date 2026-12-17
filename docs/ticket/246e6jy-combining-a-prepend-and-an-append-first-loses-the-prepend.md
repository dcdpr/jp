# Combining a prepend and an append first loses the prepend

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: package=jp_config
- **Label**: relevant-rfd=151
- **Label**: type=bug
- **Parent**: T-23q7807

A list merge carries one strategy, so a prepend followed by an append can't be
combined into a single value that still means both.
Combining them first gives a list that specifies `append`, and the prepended
elements end up after the earlier list instead of before it.

For `providers.mcp.*.arguments` layers `["mcp"]`, `{ value = ["--config",
"work.toml"], strategy = "prepend" }`, and `{ value = ["--verbose"], strategy =
"append" }`:

- merged in order: `[--config, work.toml, mcp, --verbose]`;
- the last two merged first (as an `extends` tree does), then applied: `[mcp,
  --config, work.toml, --verbose]`.

This applies to every list field and every vec merge function
(`vec_with_strategy` keeps only the later side's strategy unless the earlier
side replaces, `internal/merge/vec.rs:69-89`).
Applying dedup at resolution (T-23q7frv) does not fix it.

A combined prepend-and-append must keep its prefix and suffix separate until
merged onto a lower layer.
Add the three layers above as the red test (review comment on PR #1464,
`vec.rs:140-142`).
