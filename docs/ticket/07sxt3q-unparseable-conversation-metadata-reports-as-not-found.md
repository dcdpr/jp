# Unparseable conversation metadata reports as Not found

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-24
- **Label**: domain=conversation
- **Label**: package=jp_conversation
- **Label**: type=bug

A conversation whose `metadata.json` exists but does not deserialize is reported
as missing:

```console
$ jp q
Not found

 target  Conversation metadata
     id  jp-c17874925101
```

The file is right there.
Nothing in the output says it could not be read, what about it could not be
read, or which file to look at.

## Where it happens

`maybe_init_conversation` (`crates/jp_workspace/src/lib.rs:896`) discards the
load error:

```rust
let Ok(meta) = loader.load_conversation_metadata(id) else {
    warn!(%id, "Failed to load conversation metadata. Skipping.");
    return;
};
```

The `OnceLock` stays empty, so `Workspace::metadata` falls through to
`Error::not_found("Conversation metadata", id)`.
The reason reaches the trace log and nowhere else.
`maybe_init_events` has the same shape.

Sanitization does not catch it first: `validate.rs` only confirms
`metadata.json` is a JSON object, using `IgnoredAny` to skip the field values
([RFD 052]).
A file whose *fields* are wrong passes validation and then fails at load, which
is exactly the gap this falls into.

## Why it matters

Every unreadable-metadata case is indistinguishable from a deleted conversation,
so the reported cause is wrong rather than merely thin:

- A hand-edited `metadata.json` with a typo — [RFD 031] supports editing these
  files directly, so this is the case a user reaches on their own.
- A partially written file from an interrupted persist.
- A field whose *type* changed between two builds.
  Found this way, running two development builds against one workspace: a build
  predating [RFD 103] read a `labels` array as a string and reported the
  conversation missing.

The type-change case does not reach released binaries — a build that predates a
field skips it as unknown — so it is a hazard for people running several builds
rather than a shipping bug.
The other two are not.

All three are recoverable in seconds *if* the error names the file and the parse
failure.
As "Not found", the natural next step is to go looking for a conversation the
user believes they lost.

## Shape of the fix

Thread the load error through the lazy-init path rather than collapsing it:
`maybe_init_conversation` and `maybe_init_events` return the failure, and
`Workspace::metadata` / `events` distinguish "no such conversation" from "the
conversation is there and unreadable", carrying the path and the underlying
serde message.

`LoadError` already holds both (`jp_storage::load`), so the information exists
and is being dropped at the `OnceLock` boundary.
The work is in the callers: the init helpers are used from several read paths
that currently cannot fail.

## Not in scope

Making metadata tolerant of *unknown* fields.
It already is — `Conversation` carries no `deny_unknown_fields`, so a field
added by a newer JP is skipped, and `an_unknown_field_is_ignored` in
`conversation_tests.rs` pins that.
It is what keeps a released binary reading conversations written by a
development build.

That tolerance does not extend to a known field whose type changed, which is the
case above: no amount of unknown-field skipping helps a reader that knows
`labels` and expects a string.
Widening the reader before narrowing the writer is what covers that, and it is a
release-sequencing question rather than something this ticket can fix.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T15:34:50Z

Fixed, but the description is half right about where the error is lost.

The `OnceLock` boundary in `maybe_init_conversation` is one swallow point.
The first one is a layer lower, in
`FsStorageBackend::load_conversation_metadata`:

```rust
self.storage
    .load_conversation_metadata(id)
    .or_else(|_| self.storage.load_archived_conversation_metadata(id))
```

`or_else(|_| ..)` discards the parse error and falls through to the archive,
which does not hold the conversation, so the caller gets
`MissingConversationMetadata`.
By the time `jp_workspace` sees it the reason is already gone — threading it
through the lazy-init path alone would have surfaced "not found" with extra
steps.
Both layers are in one commit because fixing either alone changes nothing.

The archive fallback stays: a conversation living only in the archive must still
resolve by id.
It is now gated on `error.kind().is_missing()`.

In `jp_workspace`, each init helper split in two.
`try_init_conversation` / `try_init_events` return `Result<(), LoadError>`;
`maybe_init_conversation` / `maybe_init_events` stay as wrappers that drop the
error for the four read paths that cannot report one.
That leaves those four call sites unchanged and puts the discard in one
documented place, rather than six `let _ =` bindings — which also trip
`let_underscore_drop`, since `LoadError` has a destructor.
`metadata()` and `events()` call the `try_` variants and return `Error::Load`
for anything that is not `is_missing()`, so a genuinely absent conversation
still reports `NotFound`.

No new error variant was needed: `jp_workspace::Error::Load(#[from]
jp_storage::LoadError)` already existed, and `jp_cli` renders it through
`impl_from_error!` and `with_cause`, which walks the whole source chain.
The output now carries the path and the parse failure:

```
Storage load error
unable to load <...>/conversations/<id>/metadata.json
invalid type: string "not-an-array", expected a sequence at line 1 column 25
```

Test: `metadata_that_cannot_be_parsed_is_not_reported_as_missing` in
`crates/jp_workspace/src/lib_tests.rs`.
It overwrites a real conversation's `metadata.json` with `{"labels":
"not-an-array"}` — valid JSON and an object, so RFD 052 sanitization accepts
it, which is exactly the gap described above.
It asserts both the variant and that the error names the file.
Watched fail before either fix, and again with only the workspace half in place.

Related, not fixed: `Storage::load_conversation_metadata_batch` has the same
`.or_else(|_| ..)` collapse.
It feeds `ensure_all_metadata_loaded`, which only warns, so the symptom there is
a conversation vanishing from listings rather than a wrong error — that is
T-057ee4y, and it starts at the two chained `or_else` calls in
`crates/jp_storage/src/load.rs`.

[RFD 031]: ../rfd/031-durable-conversation-storage-with-workspace-projection.md
[RFD 052]: ../rfd/052-workspace-data-store-sanitization.md
[RFD 103]: ../rfd/103-multi-value-conversation-labels.md
