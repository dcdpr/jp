# Move the resource lock out of jp_storage into jp_lock

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=storage
- **Label**: package=jp_credentials
- **Label**: package=jp_lock
- **Label**: package=jp_storage
- **Label**: relevant-rfd=156
- **Label**: type=task

`jp_credentials` depended on `jp_storage` for one module, `resource_lock`, which
provides the file lock used by the credential store (since #1151).
`jp_llm` depends on `jp_credentials`, so every crate that links the providers
linked the conversation storage code as well.
RFD 156 moves turn execution into `jp_agent`, which links the providers and must
not link storage.

The module stands on its own.
It defines the `ResourceLocker` and `ResourceGuard` traits, `LockError`, and the
file, in-memory, and null lockers, and depends only on `std`, `camino`,
`thiserror`, and the platform lock calls.
`jp_storage::lock`, the conversation locking layer built on top of it, stays in
`jp_storage`.

The new crate is `jp_lock` and contains only resource locking.
Two of its three lockers do not use the filesystem, so a broader name like
`jp_fs` would be inaccurate.

`is_orphaned_lock`, which probes a lock file by path, moved from
`jp_storage::lock` into `jp_lock` as well.
With the probe there, the functions that take the OS lock stay internal to
`jp_lock`.

`.jp/mcp/tools/ticket/synced.toml` needs no changes.
The `package` label key declares a `values_hint`, so the tool schemas reference
that hint instead of listing crate names.

- [x] Add `jp_lock` and move the module into it, with its tests
- [x] Depend on `jp_lock` from `jp_storage` and `jp_credentials`
- [x] Remove `jp_storage` from the dependencies of `jp_credentials` and from the
      dev-dependencies of `jp_llm`
- [x] Point the tests in `jp_llm` and `jp_cli` at `jp_lock`
- [x] Leave no re-export of the module in `jp_storage`
- [x] Remove `libc` from `jp_storage`, and move `windows-sys` to
      `dev-dependencies` (used only by `rebuild_tests`)
- [x] Add `jp_lock` to the workspace manifest, `Cargo.lock`, and the ticket
      `package` labels
- [x] Build the workspace and run the tests for `jp_lock`, `jp_storage`,
      `jp_credentials`, `jp_llm`, and `jp_cli`
- [x] Run `cargo fmt`, and confirm `Cargo.lock` is unchanged by a build
- [x] Run `jp ticket tools sync .jp/mcp/tools/ticket`, and confirm it leaves
      `synced.toml` unchanged
