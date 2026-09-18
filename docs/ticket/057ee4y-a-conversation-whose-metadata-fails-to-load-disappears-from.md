# A conversation whose metadata fails to load disappears from every listing

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-20
- **Label**: domain=conversation
- **Label**: package=jp_conversation
- **Label**: type=bug

`Workspace::conversations()` calls `ensure_all_metadata_loaded`, which logs a
`warn!` for each conversation whose metadata will not load and leaves that
conversation's cell unset.
The iterator then `filter_map`s on `cell.get()`, so the conversation is dropped
from the result and the call still succeeds.

```rust
// crates/jp_workspace/src/lib.rs
Err(error) => warn!(%id, %error, "Failed to load conversation metadata."),
```

Every consumer therefore receives a listing that looks complete and is not: `jp
conversation ls`, `jp serve web`, and `jp_workspace_conversations` in the FFI.
Nothing in the returned value says a conversation was skipped.

A plausible input is a `metadata.json` written partially during a crash, or one
mis-edited by hand — `jp conversation edit --events` actively encourages hand
editing, so this is not a hypothetical shape.

The failure is worst in the macOS app.
`jp_ffi` installs no tracing subscriber, so the `warn!` has nowhere to go: a
conversation vanishes from the sidebar with no log line, no error, and no
indication that the list is short.
In the CLI at least the warning reaches stderr under the usual configuration.

The fix belongs at the `jp_workspace` layer rather than in any one consumer, so
that all three agree about what a workspace contains.
Something along the lines of a listing that carries the per-entry failures
alongside the conversations that did load, letting each consumer decide how to
present them — the sidebar could show a row that says the conversation could
not be read, and `jp conversation ls` could print a count of what it skipped.

Found while triaging review feedback on the macOS app PR (dcdpr/jp#1008, comment
3815419227).
Not introduced there; the app only made an existing silent failure completely
silent.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T15:35:00Z

Same mechanism as T-07sxt3q, which is now fixed for the single-conversation read
path.
The listing path is still open, and the starting point is narrower than it
looks.

`Storage::load_conversation_metadata_batch` (`crates/jp_storage/src/load.rs`)
ends each id with two chained fallbacks:

```rust
.or_else(|_| self.load_conversation_metadata(id))
.or_else(|_| self.load_archived_conversation_metadata(id));
```

The first is deliberate and documented: a stale path from the directory scan
falls back to the rescanning loader.
The second collapses a *corrupt* live file into the archive lookup, which does
not hold it, so the entry comes back as `MissingConversationMetadata`.
`ensure_all_metadata_loaded` then warns and moves on, and the conversation is
absent from every listing with no indication why.

T-07sxt3q fixed the equivalent collapse in
`FsStorageBackend::load_conversation_metadata` by gating the archive fallback on
`error.kind().is_missing()`.
The same gate applies here, but the interesting part of this ticket is what the
listing should then *do* with an entry it cannot read — a row saying the
conversation is unreadable is a different decision from returning an error, and
that is the part worth designing rather than copying.

-----

- **From**: jp
- **Date**: 2026-09-18T18:17:19Z

The gate half from comment #1 is done.
The ticket stays open for the part it says is worth designing.

`Storage::load_conversation_metadata_batch` now gates its archive fallback on
`error.kind().is_missing()`, matching what
`FsStorageBackend::load_conversation_metadata` already did.
Its comment claimed the two mirrored each other, which stopped being true when
T-07sxt3q landed; that is corrected too.

What changed for a user: `ensure_all_metadata_loaded`'s warning carries the path
and the parse failure rather than `conversation metadata not found`.
The conversation is still absent from the listing, and the listing still says
nothing about it — so the macOS app, which installs no tracing subscriber, is
exactly as silent as before.

Tests in `crates/jp_storage/src/lib_tests.rs`:

- `the_batch_loader_says_corrupt_metadata_is_corrupt_not_missing` — watched
  fail reporting `MissingConversationMetadata`, which is the bug verbatim.
- `the_batch_loader_still_finds_an_archived_conversation` — the fallback is the
  reason the collapse existed, so narrowing it needs the lookup it was there for
  pinned.
  Passed in the same red run.

What remains is the whole of the ticket's own proposal: a listing that carries
per-entry failures alongside the conversations that loaded, so `jp conversation
ls`, `jp serve web` and `jp_ffi` can each decide what to show.
That is an API change on `Workspace::conversations()` and three consumers, and
the decision about what a sidebar row for an unreadable conversation looks like
is the part worth arguing before coding.
