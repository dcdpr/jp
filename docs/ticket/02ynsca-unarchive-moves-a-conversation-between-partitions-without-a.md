# `unarchive` moves a conversation between partitions without a lock

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-15
- **Label**: domain=conversation
- **Label**: domain=storage
- **Label**: package=jp_cli
- **Label**: type=bug

`Workspace::unarchive_conversation` moves a conversation directory out of the
archive partition into the live one without holding its conversation lock.
All three call sites go in bare: `unarchive.rs:41`, `use_.rs:163`,
`use_.rs:248`.

Anything that reads the two partitions concurrently can therefore observe the
conversation in neither.
`Workspace::cleanup_stale_files` is the case that prompted this: it treats
"absent from both partitions" as grounds for pruning a session's history entry,
and falls back to `lock_info` to spot a conversation that is mid-write.
That fallback finds nothing during an unarchive, because no lock is taken.

## Scope

Cleanup's own exposure is already narrowed in `f6a3c957`: it re-reads the live
partition after the archive scan, so a single move in either direction is caught
by one of the scans.
That does not cover multiple concurrent transitions, and it does nothing for any
other reader of the two partitions.

The underlying issue is that unarchive is the one partition-moving operation
that does not participate in the conversation-locking protocol.
`archive` takes a `ConversationMut` and therefore holds the lock; `unarchive`
takes a bare `&ConversationId`.

## Notes

Fixing this means changing the signature of `unarchive_conversation` to require
proof of the lock, in the shape `archive_conversation` already uses, and
updating the three call sites to acquire it.
Worth checking whether the picker paths in `use_.rs` can acquire a lock at the
point they currently call through, or whether they need restructuring first.

## Resolution

`Workspace::unarchive_conversation` acquires its backend conversation lock before
reading archive presence and holds it through the move, metadata write and index
updates. Contention returns `LockFailed` without changing the conversation.

The public signature stays unchanged. `ConversationMut` is obtained from the
live index and persists to the live partition; requiring it for restoration
would need a separate archived-conversation access API. Internal acquisition
protects the restore callers without admitting archived data into that API.
The operation fails immediately on contention rather than opening a wait prompt.

Deterministic filesystem tests prove refusal while another guard holds the lock,
unchanged partitions and metadata on refusal, and successful restoration after
release. A checking backend proves the lock remains held during both the move
and the metadata write. The nonexistent-ID test also checks release on failure.
Both regression tests failed before the fix; the metadata-write check separately
failed with an intentionally shortened guard lifetime. Workspace and CLI package
checks and tests pass.
