# A malformed `.jp/.id` silently reassigns the workspace ID

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-19
- **Label**: package=jp_workspace
- **Label**: type=bug

`Workspace::open_with_storage_dir` reads the workspace ID with:

```rust
let id = Id::load(&storage)
    .transpose()
    .ok()
    .flatten()
    .unwrap_or_default();
```

`Id::load` returns `Option<Result<Id>>` (`id.rs:41`): `None` when the file
cannot be read, and `Some(Err(_))` when its last line fails `from_str`, which
rejects anything that is not five characters of `[0-9a-z]` (`id.rs:96-106`).
`.ok()` discards that `Err` arm, and `.unwrap_or_default()` then mints a fresh
random ID.

The consequence is not local.
`with_user_storage(&user_root, slug, id.to_string())` keys the user-local silo
by that ID, so a fresh ID selects a different silo, and `id().store(&storage)`
immediately afterwards overwrites `.jp/.id` with the replacement.
Every `--local` conversation in the original silo disappears from listings, and
the ID that would find them again is gone from disk.

## Why it is reachable

`.jp/.id` is a tracked file in this repository, so a conflicted merge in it is
ordinary.
Conflict markers fail both the length and the alphabet check.
A truncated write does the same.

Nothing is reported.
The run succeeds and simply lists fewer conversations.

## Fix

Treat only a genuinely missing ID as the new-workspace case, and propagate a
malformed one before any user storage is touched:

```rust
let id = match Id::load(&storage) {
    None => Id::new(),
    Some(result) => result?,
};
```

`Error::Id` already exists (`id.rs:97`), so `open` needs no new variant and
`jp_cli`'s `From<jp_workspace::Error>` already covers it.

## Test

A workspace whose `.jp/.id` holds invalid content: `open` returns `Error::Id`,
and the file is left exactly as it was.

## Scope

Not introduced by the move into `jp_workspace` — the same chain lived in
`jp_cli::load_workspace` beforehand and was relocated verbatim, which is why it
was left alone in that PR.
`open`'s doc comment there was widened to say an ID file that is "missing,
unreadable, or malformed" gets a fresh ID, so the behaviour is at least written
down until this lands.
That sentence should go back to describing only the missing case once it does.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T15:16:37Z

Fixed as described.
`open_inner` now matches on `Id::load` directly, so only an absent file means
"new workspace" and a malformed one propagates as `Error::Id` before
`user_data_dir()` is consulted or any silo is created.
The `open` doc comment is narrowed back to the missing case, as the Scope
section asked.

Test: `open_refuses_a_malformed_workspace_id` in
`crates/jp_workspace/src/lib_tests.rs`.
It asserts three things rather than just the return type, because the return
type is the least of the damage: `open` returns `Error::Id`, `.jp/.id` is
byte-for-byte unchanged, and the user-data directory was never created.
Watched fail first; the pre-fix output named the minted ID and the silo it had
already made.

Still open, deliberately: a *zero-byte* `.jp/.id` mints a fresh ID.
`Id::load` does `read_to_string(..).ok()?` then `.lines().last()`, so an empty
file yields `None` and is indistinguishable from an absent one at that
signature.
Closing it means changing what `None` means to four other call sites
(`jp_cli::bootstrap`, `cmd/workspace/show.rs`, `cmd/workspace/target.rs`,
`jp_workspace::roots`).
All four collapse `Err` and `None` to the same outcome today, so it looks safe,
but it is a contract change and belongs in its own commit.
Nothing in JP writes a zero-byte `.id`, so it is reachable only from a truncated
write or a mangled checkout.
