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
holds the file lock around the credential store (since #1151).
`jp_llm` depends on `jp_credentials`, so every crate that links the providers
linked the conversation storage code too.
RFD 156 moves turn execution into `jp_agent`, which links the providers and must
not link storage.

The module stands on its own.
It holds the `ResourceLocker` and `ResourceGuard` traits, `LockError`, and the
file, in-memory, and null lockers, and it uses `std`, `camino`, `thiserror`, and
the platform lock calls.
`jp_storage::lock`, the conversation layer over it, stays in `jp_storage`.

The crate is `jp_lock` and holds only the lock.
Two of its three lockers touch no file, so `jp_fs` would name more than it
holds.

`try_exclusive_lock` is public in `jp_lock`, because `jp_storage::lock` probes a
lock file by path with it.

`.jp/mcp/tools/ticket/synced.toml` is not edited.
The `package` key declares a `values_hint`, so the tool schemas describe the key
by that hint and list no crate names.

- [x] Add `jp_lock` and move the module into it, with its tests
- [x] Depend on `jp_lock` from `jp_storage` and `jp_credentials`
- [x] Remove `jp_storage` from the dependencies of `jp_credentials` and from the
      dev-dependencies of `jp_llm`
- [x] Point the tests in `jp_llm` and `jp_cli` at `jp_lock`
- [x] Leave no re-export of the module in `jp_storage`
- [x] Move `libc` out of `jp_storage`, and make `windows-sys` a dev-dependency
      there, which only `rebuild_tests` uses
- [x] Add `jp_lock` to the workspace manifest, `Cargo.lock`, and the ticket
      `package` labels
- [x] Build the workspace and run the tests of `jp_lock`, `jp_storage`,
      `jp_credentials`, `jp_llm`, and `jp_cli`
- [x] Run `cargo fmt`, and confirm `Cargo.lock` is unchanged by a build
- [x] Run `jp ticket tools sync .jp/mcp/tools/ticket`, and confirm it leaves
      `synced.toml` unchanged
