# Run a tool against a checkout of a git revision

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-10
- **Label**: domain=tooling
- **Label**: package=jp_config
- **Label**: package=jp_mcp
- **Label**: relevant-rfd=117
- **Label**: relevant-rfd=D09
- **Label**: relevant-rfd=D10
- **Label**: type=pre-rfd

Let JP add a `revision` argument to any tool that opts in, and run that tool
against a checkout of the revision instead of the working tree.
The tool itself doesn't change.

The read-only `fs_*` local tools (`fs_read_file`, `fs_list_files`,
`fs_grep_files`, `fs_grep_user_docs`) already take `revision`.
They read the blobs they need through `git ls-tree` and `git cat-file --batch`
(`.config/jp/tools/src/fs/revision.rs`), behind `options.allow_revision`.
That covers tools that can work from blobs.
Tools that need a full tree on disk can't do the same: `cargo_check` or
`cargo_test` at a revision, or `code_symbol` at a revision.
JP would have to materialize the tree for them.

## Shape

Fan-out (RFD 117, `jp_mcp::server::fan_out`) is the precedent.
JP's MCP server changes the schema it advertises for a tool, rewrites the call,
and runs the tool as-is.
A revision decorator would do the same:

1. Add `revision` to the advertised schema.
2. Remove it from the arguments before dispatch.
3. Point the tool's context root at a materialized tree for that commit.

D09's `ProjectFiles::materialize()` is the materialization step.

## Questions for the RFD

- **Opt-in and write tools.** Run against a throwaway checkout, a write tool
  (`fs_modify_file`, `git_commit`) would report success for an edit that is then
  deleted.
  JP cannot infer whether a tool is read-only, so the tool must declare it.
  Decide where that declaration lives (tool config, or a `Capability` the tool
  already declares), and whether JP refuses to wrap a tool that declares a write
  capability.
- **Materialization.** Options are `git worktree add --detach` (writes to
  `.git`), `git archive | tar`, or `git checkout` into a temp dir under a temp
  `GIT_INDEX_FILE`.
  Writing to `.git` matters for a tool declared read-only.
  D09's `materialize()` guard syncs changes back to non-filesystem backends when
  dropped.
  A commit is immutable, so a revision checkout has nothing to sync to: decide
  whether the git backend returns a cleanup-only guard, or whether D09 needs a
  separate read-only materialization mode, and whether writes made inside the
  checkout are discarded silently or reported.
- **Caching and cleanup.** Commits are immutable, so a checkout cached by commit
  SHA can be reused across calls.
  That needs a size bound, eviction, and cleanup when a call is cancelled
  partway through.
- **What the checkout lacks.** There is no `.git`, so `git_*` tools fail inside
  it.
  There are no untracked or ignored files, such as `target/`, and no external
  mounts.
  Decide whether these should be refused, documented, or partly provided (for
  example a `GIT_DIR` pointing at the real repository).
- **Access policy.** Rules are workspace-relative, so they carry over to a
  checkout with the same layout.
  Check that symlinks in the checkout resolve against the checkout root and not
  the working tree.
- **VCS neutrality.** Decide whether JP core defines a git-specific root
  provider or a general one in the D09 sense, with git as one backend.
- **Cost per tool.** A cold `code_symbol` has to index the checkout from
  scratch, which can take minutes.
  Decide whether the RFD should cover warm reuse, or only state the cost.

## Out of scope

Tools that can read blobs directly, such as the `fs_*` read tools, should keep
their own `revision` support.
Materializing a whole tree to read one file costs more than reading the one
blob.
