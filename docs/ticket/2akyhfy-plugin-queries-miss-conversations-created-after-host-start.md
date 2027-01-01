# Plugin queries miss conversations created after host start

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: relevant-rfd=072
- **Label**: type=bug

A long-running plugin can't run a turn in a conversation that another `jp`
process created after the plugin started.
The host answers that the conversation is not found.

Found by reading the code, not reproduced.

## Input that hits it

1. Start `jp review serve`.
2. In another terminal, start a conversation with `jp query --new`, and have the
   assistant start a review with `review_start`, which binds the review to that
   conversation.
3. Open the review in the browser and press **Send**.

The pass should run in the conversation, and fails instead.
Naming such a conversation when sending the first pass of an unbound review
fails the same way.

## Cause

The host looks conversations up in an index it keeps in memory
(`Workspace::acquire_conversation`).
It reads the index when it starts, and again only for `list_conversations` and
`read_events` (`refresh_conversations` in `cmd/plugin/dispatch.rs`).

The requests that lock a conversation don't read it again:

| Function          | Requests                            |
| ----------------- | ----------------------------------- |
| `lock_existing`   | `query`, `compact`                  |
| `lock_for_action` | `archive_conversation`, `set_title` |

`jp serve web` lists and reads conversations all the time, which hides the
problem there.
`jp-review` sends neither request.

PR #1545 keeps an index per root, read when a root is first used, so the same
happens in every root.

## Proposal

When the conversation is not in the index, read the index again and look once
more before answering that it is not found.
Reading it only on a miss keeps the usual case as fast as it is.

## Tasks

- [ ] A failing test: a conversation written by another `Workspace` after the
      host loaded its index, then a `query` for it
- [ ] Read the index again on a miss, in both functions
- [ ] Test that a conversation that really doesn't exist is still reported as
      not found
