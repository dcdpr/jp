# Workspaces Without User-Local Storage

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-27
- **Parent**: W-00fjx0a
- **Label**: domain=storage
- **Label**: relevant-rfd=031
- **Summary**: Per-user and per-machine state belongs in user-local storage, and
  features run without persisting that state when user-local storage is
  unavailable.

User-local storage is the User-Workspace Directory
(W-00dxybd#user-workspace-directory): the per-user directory that holds the
durable copy of every conversation, along with session mappings, conversation
locks, and mount approvals.
`jp` sets up user-local storage for every workspace in normal use.

A workspace can also run without user-local storage.
That mode exists for tests and narrow edge cases, not as a setup to design
features for.

## The rule

A feature that stores per-user or per-machine state puts it in user-local
storage.
When user-local storage is unavailable, the feature still runs without
persisting that state between runs instead of adding a fallback store elsewhere.
It must not write per-user state into workspace storage (`.jp/`), where files
can be committed and shared.

This is the default rule for new work.
Exceptions require a concrete reason.
Conversations are an exception because a conversation has to be stored somewhere
even when user-local storage is unavailable.

## Behavior by state

| State                    | Without user-local storage                                                               |
| ------------------------ | ---------------------------------------------------------------------------------------- |
| Session mappings         | Loading returns `None`, and saving returns an error                                      |
| External mount approvals | The approval store loads as empty, and new approvals are not saved                       |
| Conversations            | Conversations are written to workspace storage only, and workspace projection is ignored |
| Conversation locks       | Lock files are created in workspace storage                                              |

Only conversations and conversation locks fall back to workspace storage.

## Code locations

- `Storage::persist_conversation`, `Storage::load_session_data`, and
  `Storage::save_session_data` in `crates/jp_storage/src/lib.rs`.
- `Storage::try_lock_conversation` in `crates/jp_storage/src/lock.rs`.
- `load_approval_store` in `crates/jp_cli/src/cmd/query/mounts.rs`.
