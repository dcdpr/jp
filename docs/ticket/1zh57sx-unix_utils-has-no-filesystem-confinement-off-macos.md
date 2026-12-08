# unix_utils has no filesystem confinement off macOS

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=tooling
- **Label**: type=bug

`unix_utils` confines its utilities with a Seatbelt profile on macOS only.
Elsewhere `sandbox_profile` in `.config/jp/tools/src/unix/utils.rs` returns
`None`, and the utility runs with the parent's filesystem access.
The one check left is `validate_args`, which inspects argument strings lexically
(`clean_path::clean` plus `starts_with(root)`) and never resolves symlinks.

Two reads reach outside the workspace on Linux:

- **A symlinked operand.** `{"util": "head", "args": ["link/secret"]}`, where
  `link` is a symlink in the workspace pointing outside it.
  The argument stays inside the root lexically, so validation passes, and
  `open()` follows the link.
  Every read utility has this (`head`, `tail`, `wc`, `sort`, `jq`, `file`,
  `diff`).
- **A symlink found while walking.** `diff -r a b` follows symlinks it finds
  inside the compared trees (GNU `diff` dereferences by default), which no
  argument check can see.

The contents end up in the tool result.
Raised in review of #1434.

- [ ] Confine utilities on Linux to the workspace (Landlock, or `bwrap`), so
      walked symlinks are covered too
- [ ] Resolve existing operands with `canonicalize` in `validate_args` before
      the workspace check
- [ ] Integration test with a workspace symlink pointing outside, run on Linux
      CI
