# A symlink deny rule misses that path at a git revision

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-10
- **Label**: domain=tooling
- **Label**: package=jp_cli
- **Label**: package=jp_tool
- **Label**: relevant-rfd=076
- **Label**: type=bug

`compile_fs` (`crates/jp_cli/src/access/compile.rs`) canonicalizes an ordinary
`access.fs` rule path and builds the compiled `FsRule` from the canonical form
only.
A deny rule written on `link`, where `link -> real` in the working tree,
compiles to a deny on `real`, and the name `link` is dropped.

In the working tree that is enough: a request for `link/x` resolves through the
symlink to `real/x`, which the rule covers.
The `revision` argument of the `fs_*` read tools
(`.config/jp/tools/src/fs/revision.rs`) checks git paths lexically without
resolving symlinks.
At a commit where `link/` was a regular directory, `link/x` matches no deny rule
and its contents are returned.

Triggering this bug requires a restricted `access.fs` policy, a deny rule on a
path that is currently a symlink in the working tree, and a commit where that
path held regular files.

Raised in review of #1452.

## Fix

When an ordinary rule path canonicalizes to a different path, keep a rule for
the lexical form alongside the canonical one, with the same capabilities.
A path matching either form is then covered, in the working tree and at any
revision.

- [ ] Compile a lexical-form rule next to the canonical one when the two differ
- [ ] Test: a deny on a symlinked path refuses `fs_read_file` of that path at a
      revision where it was a regular file
