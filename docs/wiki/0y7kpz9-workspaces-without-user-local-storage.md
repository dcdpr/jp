# Workspaces Without User-Local Storage

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-27
- **Parent**: W-00fjx0a
- **Label**: domain=storage
- **Label**: relevant-rfd=031
- **Summary**: Workspace-scoped per-user and per-machine state belongs in
  user-local storage, and features run without persisting that state when no
  user-local root is configured.

User-local storage is the User-Workspace Directory
(W-00dxybd#user-workspace-directory): the per-user directory that holds the
durable copy of every conversation, along with conversation session mappings,
locks, query drafts, and external mount approvals.
Commands that run against a workspace (`Workspace::open`, `LoadIntent::Run`)
create and attach this directory on setup, and propagate an error if creating it
fails rather than falling back to running without it.

A filesystem-backed `Workspace` (`FsStorageBackend`) has no user-local storage
configured in two cases:

- **Tests** that construct `FsStorageBackend::new` without calling
  `with_user_storage`.
- **Read-only workspace opens** (`LoadIntent::Inspect`, used by `jp doctor` and
  `jp workspace show`), which call `Workspace::open_read_only` and attach the
  User-Workspace Directory only if it already exists on disk.

Neither case is a primary workflow to build fallback storage for.

## The rule

A feature that stores per-user or per-machine state for a workspace puts it in
the User-Workspace Directory.
(Cross-workspace user state, such as `jp workspace use` session records or
plugin approvals, lives in the user-global data directory instead.)
When no user-local storage root is configured on the workspace, the feature
still runs without persisting that state between runs instead of adding a second
store elsewhere.
It must not write per-user state into workspace storage (`.jp/`), where files
can be committed and shared.

This is the default rule for new work.
Exceptions require a concrete reason.
Conversations and locks are exceptions because conversations must be stored
somewhere and concurrent store operations still require exclusion when no
user-local root is configured.

## Behavior by state

In a filesystem-backed workspace with no user-local root configured:

| State                         | Without user-local storage                                                                                               |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| Conversation session mappings | Loading returns `None`, and saving returns an error                                                                      |
| External mount approvals      | The approval store loads as empty, and new approvals are not saved                                                       |
| Query drafts                  | Plugin `read_draft` returns an empty draft, `write_draft` returns an error, and `ReplyDraft::save` returns `Unavailable` |
| Conversations                 | Conversations are written to workspace storage only, and workspace projection is ignored                                 |
| Locks                         | Per-conversation and store-wide lock files are created in `.jp/locks/`                                                   |

Only conversations and locks fall back to workspace storage.

## Code locations

- `Workspace::open` and `Workspace::open_read_only` in
  `crates/jp_workspace/src/lib.rs`, and `LoadIntent` in
  `crates/jp_cli/src/workspace_load.rs`.
- `Storage::persist_conversation`, `Storage::load_session_data`, and
  `Storage::save_session_data` in `crates/jp_storage/src/lib.rs`.
- `Storage::try_lock_conversation` and `Storage::lock_store` in
  `crates/jp_storage/src/lock.rs`.
- `load_approval_store` in `crates/jp_cli/src/cmd/query/mounts.rs`.
- `ReplyDraft::save` in `crates/jp_cli/src/cmd/query/draft.rs`, and
  `draft_path`, `handle_read_draft`, and `handle_write_draft` in
  `crates/jp_cli/src/cmd/plugin/dispatch.rs`.
