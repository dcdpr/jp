# unix_utils has no filesystem confinement off macOS

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=tooling
- **Label**: type=bug

`unix_utils` confines its utilities with a Seatbelt profile on macOS only.
On other platforms, `sandbox_profile` in `.config/jp/tools/src/unix/utils.rs`
returns `None`, and the utility runs with the parent's filesystem access.
The only remaining check is `validate_args`, which inspects argument strings
lexically (`clean_path::clean` plus `starts_with(root)`) and never resolves
symlinks.

On Linux, two kinds of reads can escape the workspace:

- **A symlinked operand.** `{"util": "head", "args": ["link/secret"]}`, where
  `link` is a symlink in the workspace pointing outside it.
  The argument stays inside the root lexically, so validation passes, and
  `open()` follows the link.
  This affects every read utility (`head`, `tail`, `wc`, `sort`, `jq`, `file`,
  `diff`).
- **A symlink found while walking.** `diff -r a b` follows symlinks inside the
  compared directories (GNU `diff` dereferences symlinks by default), which
  argument validation cannot catch.

In both cases, the target file's contents are returned in the tool result.
Raised in review of #1434.

- [ ] Confine utilities on Linux to the workspace (Landlock or `bwrap`),
      covering traversed symlinks as well
- [ ] Resolve existing operands with `canonicalize` in `validate_args` before
      the workspace check
- [ ] Add an integration test with a workspace symlink pointing outside the
      workspace, run on Linux CI
