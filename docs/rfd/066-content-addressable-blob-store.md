# RFD 066: Content-Addressable Blob Store

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2025-07-17
- **Required by**: [RFD 067], [RFD 143]
- **Requires**: [RFD 149], [RFD 144], [RFD 065]
- **Summary**: Moves payloads selected by configurable rules into a
  content-addressed blob store, leaving references in `events.json`.

## Summary

This RFD adds a content-addressable blob store to JP's storage layer.
Payloads that configurable rules select move out of `events.json` into
immutable, gzip-compressed files named by the SHA-256 digest of their content,
and the event that owned a payload keeps a reference to it.
Blobs follow conversations: the user-local store holds every blob, and the
workspace store is a projection of it.
A blob is removed by the action that drops its last reference, and `jp doctor`
lists what is left over.
The store does not know what a payload means: the RFD that records a piece of
content says which of its fields are payloads.

## Motivation

`events.json` holds every payload a conversation records, inline.
That causes six problems:

- **Every persist rewrites every payload.** `persist_conversation_to` in
  `jp_storage` serializes the whole stream and rewrites `events.json`, and a
  conversation is flushed after each batch of tool responses.
  A payload recorded once is encoded and written again on every later flush.
- **Binary content does not fit.** An image is base64 text in a JSON file JP
  parses on every load.
  Fifty 1 MB screenshots are about 67 MB of it.
- **The file stops being readable.** JP designs `events.json` to be read and
  edited by hand.
  A single attached source file adds thousands of characters of encoded text
  between the lines that describe the conversation.
- **Content is duplicated.** The same file attached twice, or read by two tool
  calls, or attached in two conversations, is stored each time.
- **Loading parses everything.** Listing and metadata commands skip the events,
  but anything that reads the stream parses megabytes of payload to reach its
  structure.
- **History search would return payloads.** A tool that searches past
  conversations needs URIs, MIME types, and timestamps, and should fetch content
  only when it is relevant.

Other coding-agent harnesses show where inline storage leads.
W-0g0vtm1 records a 98 GB session file in Codex and an OpenCode database that is
92% base64 images; OpenCode has since added a content-addressed blob table
behind a flag.

Several RFDs name this store as where their payloads go: resource snapshots
([RFD 065]), checksums for deduplication ([RFD 067]), full tool output behind a
truncated response ([RFD 115]), provider replay payloads ([RFD 118]), and images
([RFD 148]).
The store therefore depends on nothing but the content types of [RFD 149], so
each of them can build on it.

## Design

### What the user sees

- `events.json` holds a reference where a payload was moved out.

- A `blobs/` directory sits alongside `conversations/`, in `.jp/` and in the
  User-Workspace Directory.

- Rules decide which payloads move, by content type and size.
  They sit in the configuration of the tool whose output they store, alongside
  the size limit of [RFD 115]:

  ```toml
  [conversation.tools.'*'.blobs]
  store = [
    { types = ["image/*"], over = "10KB" },
    { types = ["text/*"], over = "20KB" },
  ]
  
  [conversation.tools.fs_read_file.blobs]
  store = [{ over = "64KB" }]
  ```

- With no rule set, a payload over 4 KiB becomes a blob, whatever its type.

- A `--local` conversation keeps its blobs in the user-local store, as it keeps
  its other files.

- A projected conversation committed to a VCS needs its blobs in `.jp/blobs/`
  committed with it.
  `jp conversation show --files <id>` prints every path the conversation depends
  on, `events.json` and its blob files, for the user to pass to their VCS:

  ```sh
  git add $(jp conversation show --files <id>)
  ```

- `jp doctor` lists references whose blob is missing and blobs that nothing
  references.

- Commands that show content, such as `jp conversation print`, behave as before.

### Blobs and references

A **blob** is an immutable sequence of bytes stored under the SHA-256 digest of
those bytes.
A **blob reference** is that digest and the size of the content:

```rust
// jp_content
pub struct BlobRef {
    /// SHA-256 of the content.
    pub digest: Digest,
    /// Size of the content in bytes, uncompressed.
    pub size: u64,
}
```

In stored JSON, a payload field holds either its inline value or a reference:

```json
[
  {
    "type": "text",
    "text": "<base64 text>"
  },
  {
    "type": "text",
    "text": {
      "$blob": "fe98dc0123456789...",
      "size": 48211
    }
  },
  {
    "type": "image",
    "mimeType": "image/png",
    "data": {
      "$blob": "a1b2c3d4e5f67890...",
      "size": 1204331
    }
  }
]
```

The field keeps the name MCP gives it (`text`, `data`, `blob`) in both forms.
The inline form is the JSON that [RFD 149] defines, and a reference replaces
only the value.
`size` lets display and size estimates work without reading the blob.

### Which payloads become blobs

Rules decide, one payload at a time.
A rule selects payloads by type and names a size:

| Key     | Selects                                                         |
| ------- | --------------------------------------------------------------- |
| `types` | Payloads whose MIME type matches a pattern, as in [RFD 147] |
| `over`  | Payloads larger than this size                                  |

A rule without `types` matches every type.
A payload becomes a blob when it is larger than the `over` of the rule that
decides for it, and stays inline otherwise.

Rules live in the configuration of what produces the content, and there is no
list for the conversation as a whole:

| List                                    | Applies to                                     |
| --------------------------------------- | ---------------------------------------------- |
| `conversation.tools.<name>.blobs.store` | Responses to calls of that tool                |
| `conversation.tools.'*'.blobs.store`    | Responses to calls of a tool that sets no list |

A tool that sets no list inherits the `'*'` list, as it inherits `run`.
The first rule in the list whose `types` match decides.
A payload that no rule matches becomes a blob when it is over 4 KiB, whatever
its type.

- **Types.** A payload has the MIME type its block declares.
  A block that declares none is `text/plain` when it holds text and
  `application/octet-stream` otherwise, as under [RFD 147].
- **Tools of every kind.** Storing a response is the Host's decision, so the
  rules apply to built-in, local, MCP, and command plugin tools alike.
  The file that defines a tool can carry its rules with the rest of its
  configuration.
- **Finding the tool.** A tool call response does not name its tool; the request
  with the same ID does.
  A tool that is no longer present in configuration follows the `'*'` list.
- **Small binary payloads stay inline.** An icon or a short PDF under the limit
  is base64 in `events.json`, and is written wherever `events.json` is.
- **Inline text keeps the base64 encoding it has today**, so a script that
  decodes `events.json` reads it as before.
  A payload behind a reference is in a blob file.
- **Attachment handlers have no configuration of their own yet**, so an attached
  resource follows the defaults.
  A handler that gains configuration gains a `blobs.store` list for the
  resources it resolved; a resource's URI scheme names its handler.
  A reference does not record which rule produced it, so that changes no stored
  format.

The default trades files against bytes, and applies to every type: size is what
makes a payload costly inline, not its kind.
Text is resolved every time a conversation loads (see below), so each stored
text payload costs a file read per load.
Short tool responses are most payloads by count and almost none of the bytes;
keeping them inline keeps a load to one file plus the large payloads.

#### The stored form follows the configuration

Every write stores each payload in the form selected by the active rules.
After a rule changes, the next write of a conversation moves its payloads:

| Stored as | Rules select | The write                                                        |
| --------- | ------------ | ---------------------------------------------------------------- |
| Inline    | A blob       | Stores the blob and writes a reference                           |
| A blob    | Inline       | Writes the content inline, when a store on this machine holds it |
| A blob    | Inline       | Writes the reference back, when none does                        |

The write then removes a blob it no longer references, unless another
conversation references it (see [Removing blobs](#removing-blobs)).
JP does not change what a VCS has already recorded.

The RFD that defines an event says which of its fields are payloads.
`jp_conversation` exposes one visitor over the payload fields of a stream entry,
and `jp_storage` uses it in both directions.
The visitor is exhaustive over `EventKind`, as the field table in
`jp_conversation::storage` is today, so adding an event kind forces a decision
about its payloads.

### Text loads with the stream, bytes load on demand

A payload is in one of two states in memory:

```rust
// jp_content
pub enum Payload<T> {
    /// The content is in memory.
    Loaded(T),
    /// The content is in the blob store.
    Stored(BlobRef),
}
```

Text is a `Payload<String>` and binary content a `Payload<Vec<u8>>`.
The two have different consumers, and the store treats them differently:

- **Text** is resolved by the storage layer while it loads a conversation.
  A text payload is `Loaded` whenever a store on this machine holds its blob,
  and stays `Stored` only when none does.
  Code that needs text as a string uses the text projection of [RFD 143], which
  handles both states.
- **Bytes** behind a reference stay `Stored` after a load, and inline bytes are
  `Loaded`.
  A consumer that needs bytes asks the storage layer to hydrate the payloads it
  is about to use.
  The consumers are few: building a provider request (after compaction is
  applied, so only for content the request still holds), writing a file for the
  user to open, exporting a conversation, and answering a plugin.

`Payload` has no method that reads from disk.
A reference is data, and reading it is an operation of the storage layer, which
keeps `jp_content`, `jp_conversation`, and the provider adapters free of I/O.
A payload that is still `Stored` after hydration is content this machine does
not have (see [Missing blobs](#missing-blobs)).

### The storage backend

`jp_storage` gains a `BlobBackend` trait alongside the backend traits of [RFD
073]:

```rust
pub trait BlobBackend: Send + Sync + Debug {
    /// Store `bytes` where `placement` says, and return their digest.
    fn put(&self, bytes: &[u8], placement: Placement) -> Result<Digest>;

    /// Make an existing blob present where `placement` says, copying it from
    /// the other store when needed. `false` when no store holds it.
    fn place(&self, digest: &Digest, placement: Placement) -> Result<bool>;

    /// Read a blob: the user-local store first, then the workspace store.
    /// `None` when neither holds it.
    fn get(&self, digest: &Digest) -> Result<Option<Vec<u8>>>;

    /// Remove a blob from one store.
    fn remove(&self, digest: &Digest, store: Store) -> Result<()>;

    /// The digests one store holds.
    fn list(&self, store: Store) -> Result<Vec<Digest>>;
}

/// The stores that hold a blob.
pub enum Placement {
    /// The user-local store.
    Local,
    /// The user-local store and the workspace store.
    LocalAndWorkspace,
}

/// One blob store.
pub enum Store {
    /// The store in the User-Workspace Directory.
    Local,
    /// The store in `.jp/blobs/`.
    Workspace,
}
```

| Backend    | Behavior                                                     |
| ---------- | ------------------------------------------------------------ |
| Filesystem | The layout below                                             |
| In-memory  | A map from digest to bytes; used by tests and `--no-persist` |
| Null       | Stores nothing; `get` finds nothing                          |

`PersistBackend::write` settles the blobs before it writes `events.json`:

1. For each payload, choose its stored form from the rules.
2. For each payload that is a blob, choose its placement: `Local` when the
   conversation is written with `Projection::LocalOnly`, and `LocalAndWorkspace`
   otherwise.
3. `put` a loaded payload, and `place` a blob that is already referenced.
4. Write `events.json` to each root the projection selects, with the same bytes.
5. Remove any blobs that the write no longer references (see [Removing
   blobs](#removing-blobs)).

A crash between the steps leaves an unreferenced blob, never a dangling
reference.

### On disk

A blob lives under a two-level prefix taken from its digest:

```txt
blobs/
  a1/
    b2/
      c3d4e5f6789...abc.blob.gz
```

The file holds the gzip-compressed content, with no base64 and no JSON around
it.
The file name is the integrity check: hash the decompressed bytes and compare.

Blobs are gzip-compressed for two reasons:

- **Search opacity.** A compressed file does not match a text search in `rg`,
  `grep`, or an editor, which is what base64 in `events.json` is for today.
- **Size.** Source code and tool output shrink by more than half.

Binary payloads take the same path, so there is one file format.

A blob is written to a temporary file in its directory and renamed into place.
A `put` of content that already exists writes nothing.

### Blobs follow conversations

A conversation's durable copy is the user-local one, and its copy in `.jp/` is a
Workspace Projection ([RFD 031]).
Blobs work the same way: the user-local store holds every blob this machine has,
and `.jp/blobs/` is a projection of the blobs that projected conversations
reference.

| Event                                   | Blob stores                                                                     |
| --------------------------------------- | ------------------------------------------------------------------------------- |
| Read                                    | The user-local store, then `.jp/blobs/`                                         |
| Write, `Projection::LocalOnly`          | Every referenced blob is present in the user-local store                        |
| Write, `Projection::Projected`          | The same, and in `.jp/blobs/`                                                   |
| Import of a workspace-only conversation | Its blobs are copied from `.jp/blobs/` to the user-local store                  |
| `Storage::sync_projection`              | The same copy, for the blobs the synced files reference                         |
| Projection turned off                   | Its blobs leave `.jp/blobs/`, unless another conversation there references them |
| Conversation removed                    | Its blobs leave each root, unless another conversation there references them    |
| Archive or unarchive                    | Nothing; references from archived conversations count                           |

- **A read needs no rule for which copy is newer.** A digest names one content,
  so either store's copy is the blob.
- **Blobs reach the user-local store when their conversation does.** JP reads a
  conversation from `.jp/` while that copy is the newer one or the only one
  (`Storage::stream_dir`), and copies it to the user-local root on its first
  write.
  Until then its blobs are read from `.jp/blobs/`.
- **A write copies in both directions.** A blob that arrived in `.jp/blobs/`
  through a VCS is copied to the user-local store.
  A blob missing from `.jp/blobs/`, as in a checkout that ignores the directory,
  is copied back from the user-local store.
- **A blob leaves a root with its last reference there.** [Removing
  blobs](#removing-blobs) has the rule.
- **A blob that no store holds is skipped.** Its reference is written back
  unchanged.
- **A workspace without user-local storage has one store**, `.jp/blobs/`.
  Every blob is placed there.

Content is deduplicated within a store, across all conversations in it.

### Missing blobs

A blob is missing when no store on this machine holds it: it was not committed,
or it was deleted.

- **The conversation still loads.** The payload stays `Stored`, text or bytes.

- **Its reader gets a placeholder.** The text projection and the content mapping
  of [RFD 143] give the payload one line of text: the block's placeholder with a
  reason, and `[text: ...]` for text.

  | Payload | Placeholder                                               |
  | ------- | --------------------------------------------------------- |
  | Image   | `[image: image/png, 1.2 MB, missing from the blob store]` |
  | Text    | `[text: 48 KB, missing from the blob store]`              |

- **A placeholder is never stored.** It is computed for a request or for display
  and exists nowhere else.
  The stored event keeps its reference, and a write puts the reference back
  unchanged.

- **The content returns with the blob.** The next load that finds the blob
  resolves it.

- **JP says so.** A command that reads a missing blob reports it once, on
  stderr, and points at `jp doctor`, which lists every missing blob with its
  conversation, its digest, and the expected path.

What the model writes after it reads a placeholder is recorded as any response
is.
A missing blob is not a validation failure: the conversation stays in the
conversation index.

### Readers outside the CLI

- **Command plugins.** The host's `read_events` response carries text resolved
  where this machine holds its blob, and references otherwise.
  A new `read_blob` request takes a conversation and a digest and returns the
  bytes; the host answers only for a digest that conversation references.
- **`jp_ffi`.** The native app loads conversations through `jp_storage`, so text
  arrives resolved, and `jp_ffi` exposes the same blob read.
- **Hand edits.** A user repairing `events.json` writes a payload inline.
  JP reads it and moves it into the store on the next write if the rule selects
  it.

### Compatibility

**Existing conversations need no migration.** A payload written inline is always
valid, whatever its size.
A conversation with no references loads without the store being read.
Its payloads take the form its rules select the next time it is written, for the
fields its events declare as payloads; until then it stays as it is.

**An older build refuses a conversation that has references.** Blob references
are a required addition under [RFD 144], named `blobs`.
A conversation that holds a reference names `blobs` in a `format` entry, and a
build that does not implement it stops with a message that says so.
A build from before [RFD 144] fails on the reference itself, which is an object
where it expects a string.
Either way, it cannot write the conversation back, so it cannot drop a reference
or leave one without its blob.

**Finding references never requires understanding an event.** A removal and `jp
doctor` find references by walking the stored JSON for `$blob` objects, without
loading events.
A reference inside an entry this build cannot read, such as one a newer `jp`
wrote, still protects its blob.

### Concurrency

Blobs are immutable and named by their content.
Two writers of the same content produce the same bytes, and one rename wins.
A reader sees no file or the whole file.

Removal is the one operation that needs a lock.
A write that re-uses a blob finds it present, stores nothing, and then writes
its reference; a removal between those two steps would delete a blob that is
about to be referenced.
A workspace's blob stores therefore share one lock on a machine, named `blobs`
and taken through the store-wide lock of `jp_storage` (`Storage::lock_store`):

- A write holds it shared from its first `put` or `place` until its
  `events.json` is on disk.
- A removal holds it exclusively while it looks for references and deletes.

Writes do not wait for each other.
`Storage::lock_store` is exclusive today, so this adds a shared mode to it.

### Removing blobs

A blob is removed by the action that drops the last reference to it.
Nothing removes blobs in the background.

| Action                                              | Blobs it considers                     | Roots                       |
| --------------------------------------------------- | -------------------------------------- | --------------------------- |
| A conversation is removed                           | Every blob the conversation references | Each root that held it      |
| A conversation's projection is turned off           | Every blob the conversation references | The workspace root          |
| A write drops a reference that the stored copy held | The blobs behind those references      | Each root the write reaches |

The last row covers turns that were removed, events changed through `jp
conversation edit`, and a payload that a rule moved inline.

In each root, the action:

1. Collects the references the conversation's stored copy holds before the
   change.
2. Makes the change: it writes `events.json`, or removes the conversation's
   directory.
3. Looks for each reference the change dropped in every other `events.json`
   under the root's `conversations/` directory: live and archived conversations,
   and ones JP cannot load.
4. For a blob that nothing there references and that the other store does not
   hold, looks in the other root's conversations as well.
5. Removes the remaining unreferenced blobs, except when a blob is the last copy
   on the machine and is referenced by a conversation in the other root.

Most writes drop nothing and stop after step 2.

- **A root keeps a blob while any conversation in it references the blob.**
  Turning projection off removes copies from `.jp/blobs/` only, and the
  user-local store keeps them.
- **The last copy on a machine stays while either root needs it.** A read falls
  back from one store to the other, so a conversation can be reading a blob that
  only the other store holds.
  A conversation that arrived in `.jp/` through a VCS without its blob reads the
  user-local copy, for example, until its first write copies the blob over.
  Removing that copy with the last reference in its own root would leave the
  other conversation with a placeholder, which is why step 4 looks in the other
  root before deleting the last copy on the machine.
- **A file that cannot be read stops the removal.** If an `events.json` in step
  3 or 4 is not valid JSON, the action removes no blob in that root.
- **A crash leaves a blob, never a dangling reference.** The change comes before
  the removal, as `put` comes before `events.json` in a write.
- **A change made outside JP is not seen.** A hand edit of `events.json`, or a
  conversation directory that a VCS or the user deleted, leaves its blobs
  behind.

#### `jp doctor`

`jp doctor` finds what those cases leave.
It gains a blob section with two findings:

| Finding              | Meaning                                                              | Fix                                                                      |
| -------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| An unreferenced blob | A store holds a blob that no conversation in its root references     | `jp doctor --fix remove-unreferenced-blobs`                              |
| A missing blob       | A conversation references a blob that no store on this machine holds | None; the report names the conversation, the digest, and the blob's path |

Plain `jp doctor` reads and reports.
A blob is removed only when the fix is named, as with its other fixes, and the
fix removes nothing in a root that holds an `events.json` it cannot read.
The fix follows the removal rule above: it keeps a blob that is the machine's
last copy and that a conversation in the other root references.
The checks live in `jp_storage` behind `RecoveryBackend`, alongside the
conversation checks.

## Drawbacks

- **Shared conversations carry binary files in a VCS.** A workspace that commits
  conversations commits `.jp/blobs/` too, and a conversation with screenshots
  adds them to the repository.
  A `--local` conversation keeps all of its content out.
- **Removing a blob changes files a VCS tracks.** A blob removed from
  `.jp/blobs/` is a deletion for the user to commit, as the conversation's
  directory is.
- **Leftover blobs wait for the user.** A crash, a change made outside JP, or a
  removal that was skipped leaves blobs that stay until `jp doctor --fix`
  removes them.
- **The blob stores have a lock.** A removal makes writes wait while it reads
  the other conversations in its root.
- **A load opens one file per stored text payload.** A long conversation with
  hundreds of large tool responses reads hundreds of small files.
- **Text lives in two places and has two states.** A reader of the stored format
  handles an inline string and a reference in the same field, and code that
  reads text in memory handles a payload that was not resolved.
- **A projected conversation stores its blobs twice,** once in each root.
- **The storage layer grows a trait** with three implementations.

## Alternatives

### Store every payload as a blob

An earlier version of this RFD stored every payload, down to a 16-byte tool
response, so that `events.json` held no content and serialization had one path.
Rejected because text is needed on every load: each small response becomes a
file to open, and a conversation with two thousand tool calls becomes two
thousand files.
The objection to a threshold was a branch at every serialization site; with one
place that moves payloads into the store, there is one branch.

### Store only binary payloads

Rejected because large text has the same costs: a directory of attached source
files is megabytes that every persist rewrites.

### Read through the content types

The content types could hold a handle that reads its blob when first used.
Rejected because it puts file I/O behind a method call in crates that have none,
and makes every function that touches content fallible in a new way.

### Resolve everything on load

Rejected because image bytes would be read by every command that loads a
conversation, and almost none of them use the bytes.

### Wrap payloads in a `content` object

An earlier version wrote every payload as `"content": { "$blob": ... }`,
`"content": { "text": ... }`, or `"content": { "blob": ... }`.
Rejected because it changes the JSON of every content block away from the form
[RFD 149] shares with MCP, for inline payloads as well as stored ones.

### Uncompressed blobs

Rejected because text blobs would match workspace-wide searches unless every
tool is configured to ignore them.

### SQLite

Rejected because the filesystem already gives lookup by name, atomic writes, and
one file per blob that Git can track and merge.

### Reference counting

Rejected for now because a count has to be kept consistent with `events.json`
across crashes, and reading the other conversations when a reference is dropped
needs no state.
OpenCode keeps a reference table and deletes a blob when its last reference is
released (W-0g0vtm1); it does both in one database transaction, which JP does
not have across `events.json` and the store.

### A periodic sweep

An earlier version of this RFD removed unreferenced blobs with a background task
that ran at most once a day in each root.
Rejected for three reasons:

- It deleted files at a time unrelated to any command, some of them tracked by a
  VCS.
  JP changes stored data only when the user names the change (T-1n2tnwv).
- A blob stayed for up to a day after the action that made it unneeded.
- It protected a blob that was just written with an age rule, which did not
  cover a write that re-uses an older blob.
  The lock covers both.

### A directory for each kind of blob

`.jp/blobs/` could hold text and binary blobs in separate directories, for a VCS
ignore rule to target.
Rejected because it separates only those two kinds, leaves ignored copies on
disk, and puts the choice in VCS configuration.
A `--local` conversation keeps its content out of the workspace today, and
[Future Work](#future-work) describes rules that select by type and size.

### One rule list with a `tools` selector

An earlier version kept every store rule in `conversation.blobs.store` and gave
a rule a `tools` key.
Rejected for three reasons:

- Per-tool settings already live under `conversation.tools.<name>` and inherit
  from `'*'`, as the size limit of [RFD 115] does.
  A selector is a second way to name a tool.
- The file that defines a tool could not carry the tool's own rule.
- The first matching rule decides, and a list assembled from several
  configuration files depends on the order they load in.

### A rule list for the whole conversation

`conversation.blobs.store` could hold rules for every payload, read after the
lists of the payload's source.
Rejected because nothing needs it: `conversation.tools.'*'` covers every tool,
and the defaults cover attached resources until their handlers have
configuration.
It is a third place to look for one answer.
The list can be added without a format change, when content is stored that has
no source to configure, or when one rule has to cover tools and attachments
together.

### Always store binary payloads as blobs

An earlier version did, whatever their size.
Rejected because the store holds content with a type, and size is what makes a
payload costly inline: a small icon, a short PDF, or a 100-byte file costs less
in `events.json` than as a file to open.
A rule with a lower `over` moves a type out of `events.json` from any size the
user picks.

### Fail the load when a text blob is missing

An earlier version did, because text was a plain string in memory and a stand-in
could have been written back over its reference.
Rejected because it makes text that was not committed fatal on every other
machine.
A text payload that stays a reference in memory cannot be overwritten by its
placeholder.

## Non-Goals

- **Deciding what is a payload.** Each RFD that defines an event names its
  payload fields.
- **Rules for attachment handlers.** Handlers have no configuration of their own
  yet, and attached resources follow the defaults until they do.
- **Removing content from VCS history.** JP changes its own files, and the
  user's VCS is theirs to clean.
- **Encryption.** Blobs are compressed, not encrypted.
- **Git LFS.** Routing `.jp/blobs/` through large-file storage is left to the
  user's repository configuration.
- **Deduplication across stores or workspaces.**
- **Streaming access.** A blob is read into memory whole.
- **Files for terminal links.** A blob is compressed and has no file extension;
  the link files of [RFD 137] remain a separate, disposable copy.

## Future Work

### Keeping part of a conversation out of the workspace

A projected conversation's blobs are all written to `.jp/blobs/`.
A user who wants content kept out of the workspace makes the conversation local,
with `--local`, `conversation.start_local`, or `jp conversation edit --local`.
That keeps the whole conversation out.

A later RFD can keep part of one out: rules that select payloads by type and
size, whose blobs are written to the user-local store and not to `.jp/blobs/`.
A machine that holds such a blob uses the content, and any other machine reads a
placeholder, as it does for a missing blob.
The reasons to want it are repository size and privacy: a screenshot can show a
secret, and nothing scans images.
W-0g0vtm1 describes the setting Entire has for this.

It is deferred because a local conversation covers the need, and three questions
are open:

- Whether the rules are set once for the conversation, per tool, or both.
- Whether a reference records that its blob is kept local, so that removal and
  other readers need not evaluate rules.
- What a teammate's model is told in place of the content.

It adds to this design without changing it:

- **Reads and writes already handle a blob the workspace lacks**: the read finds
  it in the user-local store, a machine without it reads a placeholder, and a
  write puts the reference back unchanged.
- **A mark on a reference is a required addition under [RFD 144]**, named in a
  `format` entry.
  Every build that reads references reads `format` entries, so a build without
  the addition refuses the conversation and cannot copy the blob into the
  workspace.

## Risks and Open Questions

- **The 4 KiB default** is a starting value.
  It trades files per load against bytes left in `events.json`.
- **Key names and the fix name are provisional.**
- **Text outside the text projection.** Code that reads a text payload directly
  has to handle a reference.
- **Uncommitted blobs and branch switches.** A conversation committed without
  its blobs loads on every machine, with placeholders where the author had
  content.
  `jp conversation show --files` and `jp doctor` are the guards; a check at
  commit time is possible later.
- **A write checks each referenced blob's presence** in the stores its placement
  names.
  A reference index can replace the checks if measurements call for it.
- **A removal reads every other conversation in its root**, to find which blobs
  one of them still references, and holds the lock while it does.
  Most writes drop no reference and skip it.
  A reference index can replace the scan.
- **An unreadable conversation stops removals in its root.** Unreferenced blobs
  accumulate until it is repaired or removed, which costs disk space and cannot
  lose content.
- **File counts.** Heavy use creates many small files.
  A packed format can replace one file per blob without changing references.
- **Existing conversations** load as they are and move their payloads on their
  next write, which is one large write per conversation.

## Implementation Plan

### Phase 1: References in the content types

Add `BlobRef` and `Payload` to `jp_content`, give text and binary payload fields
the two states, and read and write the reference form in stored JSON.
Nothing produces a reference yet.
Depends on [RFD 149] Phase 3.

### Phase 2: The backend

Add `BlobBackend` with its filesystem, in-memory, and null implementations: the
directory layout, compression, atomic writes, and placement.
This phase can be merged independently.

### Phase 3: Persist and load

Add the payload visitor to `jp_conversation`, and store payloads by the default
rules in `PersistBackend::write`.
Resolve text in `LoadBackend`, add hydration for bytes, and add the placeholder
for a missing blob.
Place blobs on every write, and copy them when a workspace-only conversation is
imported and in `Storage::sync_projection`.
Write the `blobs` requirement ([RFD 144]) when a conversation gains its first
reference.
Depends on Phases 1 and 2.

### Phase 4: Rules

Add the `blobs.store` list on a tool's configuration and on the `'*'` defaults.
Depends on Phase 3.

### Phase 5: Removal and `jp doctor`

Add `remove` and `list` to `BlobBackend`, a shared mode to the store-wide lock,
and the `blobs` lock.
Remove blobs when a conversation is removed, when its projection is turned off,
and when a write drops a reference.
Add the two blob findings and the `remove-unreferenced-blobs` fix to `jp
doctor`.
Test the two-root case: a conversation in `.jp/` whose blob only the user-local
store holds keeps that blob when the last user-local reference is removed, and
when the fix runs.
Depends on Phase 3.

### Phase 6: Other readers

Add the plugin `read_blob` request, the `jp_ffi` blob read, and `jp conversation
show --files`.
Depends on Phase 3.

### Phase 7: Attached resources

Declare the payload fields of a chat request's resources to the payload visitor,
so the snapshots [RFD 065] records inline follow the default rules.
A snapshot stored inline takes the form the rules select the next time its
conversation is written.
Depends on Phase 3 and [RFD 065] Phase 3.

## References

- [RFD 031]: Durable conversation storage and workspace projection.
- [RFD 065]: Resource snapshots, whose content is a payload.
- [RFD 067]: Resource deduplication, which matches on blob digests.
- [RFD 073]: The storage backend traits.
- [RFD 115]: Bounded tool output, which wants full output kept somewhere.
- [RFD 118]: Provider replay payloads.
- [RFD 137]: Link files.
- [RFD 148]: Images in tool call responses.
- [RFD 149]: The content types that hold payloads.
- [RFD 144]: Stored format compatibility, and the `format` entry.
- [RFD 147]: Resource compaction, whose `types` and `over` selectors the rules
  reuse.
- W-0g0vtm1: How other harnesses store image bytes and share sessions.
- T-1n2tnwv: Why JP changes stored data only when the user names the change, and
  where `jp doctor` comes from.

[RFD 031]: 031-durable-conversation-storage-with-workspace-projection.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 067]: 067-resource-deduplication-for-token-efficiency.md
[RFD 073]: 073-layered-storage-backend-for-workspaces.md
[RFD 115]: 115-bounded-tool-output.md
[RFD 118]: 118-provider-response-artifacts.md
[RFD 137]: 137-stable-storage-for-link-files.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 147]: 147-resource-compaction-policy.md
[RFD 148]: 148-images-in-tool-call-responses.md
[RFD 149]: 149-shared-content-model.md
