# RFD 150: Config Merging Is Associative

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-16
- **Summary**: Requires config merging to be associative, so layers combined
  first resolve the same as layers applied in order.

## Summary

Merging config partials is associative: combining two layers first and then
applying the result gives the same config as applying them one after the other.
Every path that merges partials must satisfy this law, and any merge that
violates it is a bug.

## Context

A config partial does two jobs.
It is one layer's contribution (a file, a `--cfg` argument, a conversation
delta), and it is the state accumulated from the layers below.
JP regularly combines contributions before applying them: an `extends` tree is
merged into one partial before the layer it belongs to is applied, `--cfg` files
are loaded the same way, and a conversation's deltas are folded onto its stored
snapshot.
For a partial to keep the same meaning regardless of how layers are grouped,
combining layers first must resolve to the same config as applying them one by
one.

Currently, merging is not associative.
Merging three layers in order and merging the last two first resolve to
different configs for every mergeable type:

| Field                     | `a`, `b`, `c`                                 | In order           | `b`, `c` first                 |
| ------------------------- | --------------------------------------------- | ------------------ | ------------------------------ |
| `mcp.*.arguments`         | `[-c, script]`, `[mcp]`, append `[--verbose]` | `[mcp, --verbose]` | `[-c, script, mcp, --verbose]` |
| `mcp.*.variables`         | `{[X], dedup = true}`, `[Y]`, `[X]`           | `[X, Y]`           | `[X, Y, X]`                    |
| `editor.envs`             | `{[A], dedup = false}`, `[X]`, `[X]`          | `[A, X, X]`        | `[A, X]`                       |
| `assistant.system_prompt` | `"A"`, `"B"`, append `"C"`                    | `"B\n\nC"`         | `"A\n\nB\n\nC"`                |
| `providers.mcp`           | `{a}`, replace `{b}`, `{c}`                   | `[b, c]`           | `[a, b, c]`                    |
| `template.values` array   | `[1]`, append `[2]`, append `[3]`             | `[1, 2, 3]`        | `[3]`                          |

The `arguments` row assumes a replace default for `arguments`, which is how the
problem surfaced.
Append is the one default under which a list that omits its strategy still
merges correctly, so these bugs stayed hidden until a field defaulted to
something else.

The causes are values whose meaning depends on merge order (a plain list
entering a sub-merge before its field's default strategy applies), merge
metadata that a sub-merge drops or applies too early (`replace`, `dedup`), and
conversation deltas that rely on a field's default strategy instead of
specifying the strategy they need.

## Decision

For any config partials `a`, `b`, and `c`:

```text
merge(a, merge(b, c)) == merge(merge(a, b), c)
```

The rule covers every path that merges partials: config files, `extends` trees,
`--cfg` files and assignments, conversation config deltas, and the contents of
`JsonValue` fields.

Equality is between the resolved configs, not the partials: two partials can
carry the same meaning in different shapes.

This law complements the two existing config delta laws:

- Folding the delta between two configs onto the first reproduces the second.
- The delta between two equal configs is empty.

## Consequences

- Every mergeable type (`MergeableVec` under each of its merge functions,
  `MergeableString`, `MergeableMap`, and `JsonValue`) is tested against the law,
  with layers parsed from TOML as config files are.
- A value that omits a strategy uses its field's default on both sides of a
  merge, so its meaning does not depend on merge order.
- Merge metadata survives sub-merges.
  A `replace` followed by an `append` is a `replace` of the combined value, and
  `dedup` takes effect once, on the resolved value, rather than inside each
  merge.
- A config delta specifies every merge property its fold relies on, so it
  reproduces the same value regardless of the field's default strategy or
  earlier settings in the conversation stream.
- Changing a field's default merge strategy only affects how newly authored
  values for that field are interpreted; already-merged partials and recorded
  deltas keep their meaning.
- Any merge that violates this law is a bug.

The work to bring all mergeable types into compliance is tracked in [T-23q7807].

## References

- [RFD 144] covers reading conversation data written under older merge defaults.
- [T-23q7807] tracks the fixes.
- PR #1464 surfaced the problem.

[RFD 144]: 144-stored-conversation-format-compatibility.md
[T-23q7807]: ../ticket/23q7807-make-config-merging-associative.md
