# Read a list's unstated strategy the same on both sides

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_config
- **Label**: relevant-rfd=151
- **Label**: type=bug
- **Parent**: T-23q7807

A plain list's meaning came from the field's merge function, but only when the
list arrived as the later side of a merge.
As the earlier side, or as the first value of a sub-merge, it carried no
strategy at all, so a merge read it differently depending on where it sat.

With `arguments` defaulting to `replace` (PR #1464), a file that sets `command =
"bookworm"` and `arguments = ["mcp"]`, extended by a file that appends
`--verbose`, combined into a list stating `append`.
Layered onto a workspace entry running `sh -c "exec bookworm mcp"`, it resolved
to `-c "exec bookworm mcp" mcp --verbose` (review comment on PR #1464,
`vec.rs:162`).

`replacing_vec_with_strategy` reads a list that states no strategy as `replace`
on both sides of the merge, so a plain `[a]` followed by an appended `[b]`
merges into a replacing `[a, b]`.

The fix lives in the merge function rather than in schematic.
Having schematic call every field's merge function on the first value it gets
needs a stand-in previous value for every field, and each merge function then
reshapes the first value: `ordered_vec_with_strategy` would stamp `dedup =
false` on every first `variables` list, which `config set` would record into
conversations.
The only merge function that reads an unstated strategy differently by position
is the replacing one, since `append` (every other list field's default) combines
the same either way.

- [x] `an_extends_tree_keeps_its_replacing_arguments_when_layered`
      (`util_tests.rs`) loads the two-file `extends` tree with
      `load_partial_at_path`, merges it over the `sh` entry, and resolves to
      `["mcp", "--verbose"]`.
- [x] `argument_merges_are_associative` (`providers/mcp_tests.rs`) covers the
      `arguments` row of the associativity table.
