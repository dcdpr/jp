# Apply list and string dedup once, at resolution

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=151
- **Label**: type=bug
- **Parent**: T-23q7807

`dedup` is a sticky setting by design (#537, #887): a layer that doesn't mention
it inherits the last explicit value.
That stays.
What breaks associativity is applying it during each merge:

- `vec_with_strategy` removes duplicates inside every merge
  (`internal/merge/vec.rs:63-83`).
  A sub-merge that hasn't seen the sticky setting from below applies the default
  instead.
- `ordered_vec_with_strategy` writes `dedup = false` partway through the chain
  (`vec.rs:125-129`), overriding an explicit `true` from a lower layer that the
  sub-merge never saw.
- `string_with_strategy` skips an already-present block at merge time
  (`internal/merge/string.rs:62`).

Merges combine values and carry the setting (last explicit value wins).
Dedup runs once, when the partial is resolved, using the last explicit setting,
or the field's default when no layer set one.
`ordered_vec_with_strategy` declares its default instead of stamping it.

Strings need a representation change: block, contains, and exact matching can't
run on a joined string, because the boundaries between contributions are gone.
`MergedString` carries its contributions (text and separator) until resolution
and joins them there.

Behavior change, to note in the commit: a `dedup = false` partway up the chain
keeps duplicates added below it, and a `dedup = true` removes all of them.
`dedup` describes the finished value.
Diamonds stay covered by #887's one-entry-per-file `extends` reduction.

Acceptance: the `variables` and `editor.envs` rows of the associativity table
pass, along with `a = { value = [X], dedup = true }`, `b = [X]`, `c = { value =
[Y], dedup = false }`, which resolves to `[X, X, Y]` both ways.
The no-op delta tests in the parent ticket stay green; #1324's third bug
(folding an unrelated delta deduplicated untouched lists) is the regression to
watch.
