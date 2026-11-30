# Write test conversations through the production persist path

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=storage
- **Label**: package=jp_storage
- **Label**: type=task

`FsStorageBackend` exposes three fixtures to other crates' tests, all forwarding
to `Storage`:

- `write_test_conversation` (34 uses in 13 files): writes `metadata.json`,
  `base_config.json`, and `events.json` into the workspace root with plain `fs`
  calls.
- `read_test_events_raw` (26 uses, all in `jp_cli`'s turn-loop and `lib` tests):
  reads a conversation's `events.json` as text, searching both roots.
- `create_corrupt_test_conversation_dir` (3 uses): writes a `metadata.json` that
  is not JSON.

The production write is `PersistBackend::write`, through
`Storage::persist_conversation`.
With no user-local root it writes the workspace copy only, which is what
`write_test_conversation` does, so those tests can use the production path and
exercise its atomic, idempotent write instead of a parallel one.

With a user-local root the two differ: `persist_conversation` always writes the
user-local copy, while the fixture leaves a workspace-only conversation,
matching one that another contributor committed and the local user has not
modified.
That is a real state no production write creates from nothing, so a fixture for
it is legitimate, and should say so in its name (for example
`write_external_conversation`).

`create_corrupt_test_conversation_dir` exists to write data the production path
refuses to, and stays.
`read_test_events_raw` asserts on the serialized format, so reading the file is
its purpose; it stays unless a test only needs the decoded events, which
`LoadBackend` returns.

Whichever stay remain behind `jp_storage`'s `fixtures` feature with the other
cross-crate fixtures.

- [ ] Switch `write_test_conversation` callers whose placement is incidental to
      `PersistBackend::write`
- [ ] Keep, and rename, a fixture for workspace-only conversations if a test
      needs one
- [ ] Check whether each `read_test_events_raw` caller needs the raw file or
      only the events
