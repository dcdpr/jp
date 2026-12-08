# Lock conversations in tests through `lock_conversation`

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=storage
- **Label**: package=jp_cli
- **Label**: package=jp_workspace
- **Label**: type=task

`Workspace::test_lock` builds a `ConversationLock` by hand with a
`NoopLockGuard`, so the 96 test call sites using it (17 files, 32 of them in
`jp_workspace/src/lib_tests.rs`, 27 in `jp_cli`'s `fork_tests.rs`) never run the
production `lock_conversation`.
That path is the one users hit.

The workspace already injects its locking: `Workspace` holds a `locker: Arc<dyn
LockBackend>`, `Workspace::in_memory` wires it to an `InMemoryStorageBackend`,
and `with_locker` takes any backend, `NullLockBackend` included.
The fixture duplicates a seam that exists.

`lock_conversation(handle, None)` is not a drop-in replacement:

- It calls `sync_conversation`, reloading the conversation from the store before
  handing it out.
  `test_lock` uses whatever is cached.
- It resolves the write projection with `acquired_lock_projection`, where
  `test_lock` uses `lock_projection`.
- It returns `LockResult::AlreadyLocked` when the conversation is held.
  `test_lock` never contends, so a test holding two locks on one conversation
  passes with `test_lock` and fails under `lock_conversation`.

A test that breaks on the switch is depending on one of these.
Fix the test, or record why the production behavior is wrong, rather than
keeping a bypass for it.

`ConversationLock::new` with a `NoopLockGuard` in
`jp_workspace/src/conversation_lock_tests.rs` tests the lock type itself and
stays.

- [ ] Replace the `test_lock` call sites with `lock_conversation`
- [ ] Settle each test that depended on the differences above
- [ ] Delete `Workspace::test_lock`
