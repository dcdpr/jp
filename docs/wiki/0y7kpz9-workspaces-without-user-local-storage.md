# Workspaces Without User-Local Storage

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-27
- **Parent**: W-00fjx0a
- **Label**: domain=storage
- **Label**: relevant-rfd=031
- **Summary**: User-local storage is the normal case, and a feature that needs
  it does less in a workspace that has none.

User-local storage is the User-Workspace Directory
(W-00dxybd#user-workspace-directory): the per-user directory that holds the
durable copy of every conversation, along with session records, locks, and
approvals.
`jp` sets it up for every workspace in normal use.

A workspace can also run without it.
That mode exists for tests and a few edge cases.
It is not a setup to design features for.

## The rule

A feature that keeps per-user or per-machine state keeps it in user-local
storage, and does less when there is none.
It gets no second implementation that keeps the same state somewhere else.

Without user-local storage, such a feature still runs and remembers nothing
between runs.
It does not write the state into the workspace directory in its place, where it
would be committed and shared.

This is the default for new work.
An exception needs a reason, as conversations have: a conversation has to be
stored somewhere.

## What happens today

| State                        | Without user-local storage                      |
| ---------------------------- | ----------------------------------------------- |
| Session records              | None is loaded, and saving one returns an error |
| Approved targets of external | The approval store reads as empty               |
| access rules                 |                                                 |
| Conversations                | Written to the workspace directory only, and    |
|                              | the projection setting is ignored               |
| Conversation locks           | The lock file is placed in workspace storage    |

Conversations and their locks are the two that fall back to the workspace
directory.

## Where this is in the code

- `Storage::persist_conversation`, `load_session_data`, and `save_session_data`
  in `crates/jp_storage/src/lib.rs`.
- `Storage::try_lock_conversation` in `crates/jp_storage/src/lock.rs`.
- `load_approval_store` in `crates/jp_cli/src/cmd/query/mounts.rs`.
