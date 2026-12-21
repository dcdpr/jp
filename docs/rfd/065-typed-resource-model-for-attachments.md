# RFD 065: Typed Resource Model for Attachments

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-03-20
- **Required by**: [RFD 067], [RFD 135], [RFD 145], [RFD 147], [RFD 066], [RFD
  143]
- **Requires**: [RFD 149]
- **Summary**: Replaces opaque attachments with typed MCP-aligned `Resource`
  snapshots, recorded as content blocks of the user message that attached them.

## Summary

This RFD replaces the opaque `Attachment` type with the typed `Resource` of [RFD
149], which carries a canonical URI, a MIME type, and MCP annotations.
An attached resource is recorded once, as a content block of the user message of
the turn where it is attached, instead of being resolved again for the start of
every request.
A snapshot is refreshed by attaching the resource again.

## Motivation

[RFD 058] introduces typed content blocks for tool responses, where tools return
`resource` blocks with URIs, MIME types, and structured content.
This metadata supports resource-level features such as formatting control and
deduplication ([RFD 067]).

Attachments do not expose this metadata, and JP resolves them on every
invocation instead of recording them where they were attached.
This creates three problems:

### No shared identity space

Attachment handlers receive canonical URLs via `AttachmentConfig`, but the
resolved `Attachment` type only carries `source: String` (a human-readable
label), an optional `description`, and `AttachmentContent` (text or binary).
The `source` field is a display label whose format varies by handler: the file
handler sets it to the relative path (`"src/main.rs"`), the HTTP handler sets it
to the full URL, and the command handler sets it to the command string (`"git
diff --cached"`).

[RFD 067] needs to match resources across tool calls and attachments, which is
the primary use case in its Motivation section.
When a tool returns `resource { uri: "file:///src/main.rs" }` and a file
attachment has `source: "src/main.rs"`, both refer to the same file, but JP has
no reliable way to connect them.
Without a canonical URI on both types, deduplication cannot work across the tool
and attachment boundary, leaving a permanent asymmetry between typed tool
responses ([RFD 058]) and opaque attachments.

### Wrong insertion point

Attachments are resolved at the start of each `jp query` invocation and
prepended to the first user message, regardless of when they were added to the
conversation.
A resource attached at turn 30 appears at turn 0.
This has four consequences:

1. **Cache invalidation.** Unchanged content preserves the prompt cache (same
   tokens at the same position), but changing even a single byte at position 0
   invalidates the cache for the entire conversation history.

2. **Rejected requests and lost reasoning.** Claude models with preserved
   thinking bind each replayed `thinking` block to the content before it
   ([prefix checks][anthropic-prefix]), and the first user message precedes all
   of them.
   Claude Fable 5.2 answers a changed attachment with a 400, and JP retries
   without the conversation's earlier reasoning (T-1p4mce7).
   Anthropic's advice is to build the first message once and to store any
   context added to a message with that message.
   [RFD 105] removes the same cause for `system` and `tools`.

3. **Semantic mismatch.** The user's message at turn 30 ("look at this file")
   refers to content placed 30 turns earlier, forcing the LLM to connect a
   recent instruction with distant context.

4. **Inconsistency with tool calls.** Tool results appear at the turn where the
   tool was called, whereas attachments appear at turn 0.
   Two mechanisms for delivering resources to the LLM follow different rules.

### Dynamic resources force unnecessary invalidation

For resources with inherently dynamic content (command output with timestamps,
`git status`, web pages), re-resolution at turn 0 produces different content on
every invocation.
This invalidates the cache on every turn, even when the LLM does not need fresh
data.
On Claude Fable 5.2, every such invocation is also rejected once and repaired by
dropping the earlier reasoning (T-1p4mce7).
An attachment that changes as rarely as the current date has the same cost once
a day, which is the example Anthropic's documentation uses.
The current model gives JP no way to distinguish between content that changed
because the user edited a file and content that changed because command output
includes a timestamp.

## Design

### Overview

The `Attachment` type is replaced by a `Resource` type aligned with MCP's
resource specification: canonical URI, MIME type, annotations, and typed
content.
A resource is a content block ([RFD 149]), and an attached resource is recorded
in the user message of the turn where it was attached.
The `conversation.attachments` config field continues to declare what should be
attached, and attaching a resource again records a fresh snapshot through its
original handler.

### MCP-compatible superset

[RFD 149] defines the content types, `Resource` among them, and the rule they
follow: every type is constructible from the fields MCP provides alone, and a
field JP adds is optional.
Attachment handlers and local tools may fill in the fields JP adds when they
have the data.

### The `Resource` type

Handlers return `Vec<Resource>` instead of `Vec<Attachment>`.
`Resource` is the type [RFD 149] defines: a URI, content as text or bytes, a
MIME type, MCP annotations, and the optional JP fields `name`, `title`,
`description`, and `formatted`.
This RFD says how attachment handlers fill it in.

`Resource` is the single canonical type for resource content across JP:
`ChatRequest.resources` carries `Vec<Resource>` for attachments, and
`ContentBlock::Resource` wraps `Resource` for tool responses.
The `name` field replaces `Attachment.source`, and `uri` gives a resolved
resource the identifier it lacks today.

Following [RFD 149]'s superset rule, the fields split into two tiers:

- **MCP core (`uri`, `content`, `mime_type`, `annotations`):** Sufficient to
  construct a `Resource` from any MCP tool response or resource read.
- **JP extensions (`name`, `title`, `description`, `formatted`):** All
  `Option<T>`, defaulting to `None` for MCP-sourced resources.
  Attachment handlers populate `name` (and optionally `title`, `description`,
  and `formatted`), and local tools may set `formatted`.

Because a single type serves all resource paths without separate stripped-down
variants, [RFD 067]'s content tagging works identically regardless of source: it
uses the same URI space, computes checksums against raw `content` rather than
`formatted`, and applies the same matching algorithm.

### Declarations and resource URIs

An attachment has two distinct identifiers:

| Identifier      | Names                                   | Computed by                               |
| --------------- | --------------------------------------- | ----------------------------------------- |
| Declaration URL | One entry of `conversation.attachments` | `Handler::canonical`, without I/O         |
| Resource URI    | One resolved resource                   | The handler, when it resolves the content |

The two are often not one to one.
A glob pattern or a directory resolves to one resource per file.
A Bear search resolves to one `bear://get/<id>` resource per note, none of which
carries the search's URL.
A declaration can also resolve to no resource at all.

**The declaration URL** is the canonical form of the entry, which
`Handler::canonical` returns today.
Equivalent spellings of a declaration give one URL, and computing it reads no
content, starts no process, and makes no network request.
A file declaration is rooted at the workspace (`file:///src/main.rs`), so its
URL is the same in every checkout.
The [resolution logic](#resolution-logic) identifies a declaration by this URL.

**The resource URI** identifies the content.
Each handler produces it, with the metadata for its scheme:

- **File handler:** A `file:///` URI rooted at the workspace, like its
  declarations, with `.` and `..` segments resolved.
- **HTTP handler:** The normalized URL (lowercase scheme and host, resolved
  path).
- **Command handler:** The original `cmd://...` URL.
- **Bear handler:** `bear://get/<id>` for each note.

A resource that holds text carries no MIME type.
A binary resource carries the type detected for its content, which a provider
needs to deliver an image or a PDF.

Handlers are expected to populate `name` with the most human-readable identifier
for their scheme (relative path for files, URL for HTTP, note title for Bear,
command string for `cmd`), even though the type leaves `name` as
`Option<String>` so MCP tool responses can omit it.

### Resources in the user message

A resource is a content block, and a block sits in the message that brought it
into the conversation ([RFD 149]).
For an attachment the user declares, that is the user message of the turn where
it is attached.

`ChatRequest` holds the message's text and its resource blocks:

```rust
pub struct ChatRequest {
    /// The user's query or message content.
    pub content: String,

    /// Optional JSON schema constraining the assistant's response format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Map<String, Value>>,

    /// Resources attached to this message.
    ///
    /// Each resource is a snapshot of its content at the time this
    /// ChatRequest was created. Resources are never re-resolved or
    /// updated retroactively.
    ///
    /// Stored in `content`; see "Stored format".
    pub resources: Vec<Resource>,
}
```

The struct is a typed view of a fixed layout: one text block, then the resource
blocks.

### Stored format

A request's resources are stored in its `content`, which takes two forms.

A request without resources is written in the **string form**, as every request
is today:

```json
{
  "type": "chat_request",
  "content": "Review this file."
}
```

A request with resources is written in the **array form**: the message as one
`text` block, followed by one `resource` block for each resource, in the content
block JSON of [RFD 149].

```json
{
  "type": "chat_request",
  "content": [
    {
      "type": "text",
      "text": "Review this file."
    },
    {
      "type": "resource",
      "resource": {
        "uri": "file:///src/main.rs",
        "name": "src/main.rs",
        "text": "<base64 text>"
      },
      "_meta": {
        "computer.jp/attachments": [
          "file:///src/main.rs"
        ]
      }
    }
  ]
}
```

- The stored event has no `resources` key.
- Each resource block names the declarations it was resolved for, by their URLs,
  in `_meta` under `computer.jp/attachments`.
  [RFD 149] puts JP data that has no field of its own there.
- `name`, `title`, `description`, and `formatted` are keys of the `resource`
  object, beside `uri`, and each is omitted when unset.
- The message text is stored as it is today.
  Resource text is base64-encoded at rest, as tool response text is, so the
  contents of attached files stay out of text searches.
  `formatted` text is encoded the same way.
- Resource content is stored inline, binary content as base64.
- An array in any other layout fails to load, and so does a resource block that
  holds a key JP does not know.

> [!TIP]
> [RFD 066] moves payloads selected by its rules (by default, content over 4
> KiB) to a blob store, leaving a reference in the stored block.
> [RFD 143] stores a tool call response's `content` in the same two forms.

### Compatibility

**Existing conversations need no migration.** Every request stored today is a
valid string-form request.
It loads with no resources and is written back as it was.

**An older build cannot load a request that has resources.** It reads `content`
as a string and fails on the array, so it cannot write the conversation back
without the snapshots.

Attached resources are a required addition in the terms of [RFD 144], and no
`format` entry names them.
Every build that reads `format` entries also reads the array form, so an entry
would never be what stops a build.

### Snapshot semantics

A resource attached at turn N captures the content as it exists at turn N. The
content is frozen in the `ChatRequest` event and never changes, matching tool
call results (`fs_read_file` at turn 3 shows the file as it was at turn 3,
regardless of subsequent edits).

This model provides four guarantees:

- **Immutable history.** Content never changes retroactively, so no earlier
  message of a request changes between invocations.
- **Semantic correctness.** The user's message at turn N refers to the content
  as it was at turn N. If the user says "review this file" at turn 5, the
  resource content matches what the user saw at turn 5.
- **Consistency with tools.** Attachments and tool results follow the same
  snapshot pattern.
- **Stable dynamic resources.** A `cmd://git status` snapshot at turn 3 captures
  the status at turn 3 instead of re-running on every subsequent turn.

This reverses a premise in [RFD 015]'s motivation, which set aside freezing
content at attachment time because the LLM would work on stale content.
Here a snapshot is what the user's message referred to, and refreshing content
is an explicit action.

### Resolution logic

At each `jp query` invocation, JP decides which declared attachments to resolve
with one rule:

> Resolve a declared attachment for the current turn only if no recorded
> resource names it, or if this invocation attaches it explicitly with
> `--attach`.

A recorded resource **names** the declarations it was resolved for: JP writes
their URLs on the resource block when it records the snapshot (see [Stored
format](#stored-format)).
A resource that a tool returned names no declaration, so a tool that read the
same file does not stand in for the attachment.
The rule reads the stored stream, not a compacted view of it (see [Interaction
with conversation compaction](#interaction-with-conversation-compaction)).

An explicit `--attach` always resolves, because the user asked for the current
content, and records a `ConfigDelta` as before.
The planner therefore receives two sets: the effective
`conversation.attachments`, into which the command line's values are already
merged, and the declarations passed to `--attach` in this invocation.
Without the second set, attaching a declaration that a recorded resource already
names would be skipped.

The rule gives:

- **New conversation (`jp query --new`):** The stream is empty, so every
  declared attachment resolves and lands in the first `ChatRequest`.
- **`--attach bar.rs` at turn 5:** `bar.rs` resolves and is recorded at turn 5.
- **`--attach foo.rs` at turn 10, attached before at turn 0:** `foo.rs` resolves
  again at turn 10.
  The LLM sees both snapshots.
- **Turn 6 with no `--attach`:** `bar.rs` is still declared, the snapshot of
  turn 5 names it, and it is not resolved.
- **An attachment added to the config before a follow-up:** No resource names
  it, so it resolves on the next turn, and the declarations that are named are
  skipped.
- **A glob pattern or a directory:** The declaration resolves once, to the files
  it matches then, and every snapshot names it.
  A file that starts matching later is not attached; `--attach` with the pattern
  resolves it again.
- **A search:** A Bear search is one declaration, and each note it finds is a
  resource that names it.
  The search is not run again.
- **A declaration that resolves to nothing:** No resource names it, so it is
  resolved again on the next invocation.
- **Two declarations that resolve to one resource in the same invocation:** One
  snapshot is recorded, and it names both.
- **A second checkout:** A declaration URL does not depend on where the
  workspace is checked out, so a conversation continued from another checkout
  finds its snapshots and reads no file.
- **`jp conversation fork`:** A fork that copies turns copies their snapshots,
  so their declarations stay named.
  A fork that omits the turns carrying a resource resolves the declaration on
  its first query.
- **A request that is sent again:** `jp query --replay`, and `--no-edit` when it
  sends the trailing request again, replace a request that holds resources.
  The declarations those resources name are resolved again, as if attached
  explicitly, and the new snapshots replace the old ones on that request.

The file handler's exclude patterns produce no resource of their own.
They narrow what the patterns resolved in the same invocation match.

An attachment named directly that fails to resolve aborts the query before a
turn is written, so no resource names it and the next invocation tries again.
Two cases are skipped with a warning instead: an unreadable file matched by a
pattern, and a `jp://` attachment whose conversation was archived or removed.

> [!TIP]
> [RFD 135] also stores `Resource` snapshots on `Decision` events when `jp
> decide -a` resolves an attachment in a conversation.
> A snapshot on a `Decision` event names its declaration as well, so the next
> `jp query` reuses it without resolving the attachment again.

> [!TIP]
> [RFD 145] adds an `add_attachment` tool with which the assistant attaches.
> The tool returns the resource in its tool call response, which is the message
> that brings it into the conversation, and declares the attachment in
> `conversation.attachments` as `--attach` does.
> The resource in that tool call response names the declaration added by that
> call.

### Config and `--attach`

`conversation.attachments` remains the declaration mechanism, and `--attach` on
a follow-up query continues to record a `ConfigDelta` that adds the declaration:

- `jp attachment add` records the declaration on the conversation.
  The resource resolves on the next query, and only if no recorded resource
  names the declaration, so adding one that is already attached does not refresh
  it.
  `add` has no turn to record a snapshot in; `--attach` on a query does.
- `jp attachment ls` lists the declarations.
- `jp attachment print` resolves a resource and prints its content.
- `jp attachment rm` removes the declaration and leaves content already in the
  stream untouched.
  It says so when a recorded resource names the removed declaration: that
  content stays in the conversation and is still sent.
- `jp conversation fork` carries the declarations forward.

### Refreshing resources

A snapshot is refreshed by attaching the resource again, which records a new
snapshot in addition to the old one.
The refresh goes through the attachment handler because only the handler knows
how to produce content for its scheme.
Tools like `fs_read_file` are configured tools that may not be enabled, and many
attachment schemes (Bear notes, command output) have no corresponding tool.

The user attaches again with `--attach` (see [Resolution
logic](#resolution-logic)).
JP does not re-resolve attachments on its own.

> [!TIP]
> [RFD 145] lets the assistant attach again, with the `add_attachment` tool,
> when it expects a snapshot to be stale.

When a resource is attached again and its content has changed, the earlier
snapshot becomes stale.
It remains in the stored conversation and in the request.
Whether a later snapshot lets JP omit an earlier snapshot from the request is
left to [RFD 067] and to compaction.

> [!TIP]
> [RFD 147] adds a resource policy to compaction.
> It replaces a resource with a placeholder that keeps its URI, MIME type, and
> size, in a user message or in a tool call response.

#### Resolving selected declarations

A handler resolves every URL it holds in one call.
The resolution logic resolves only the declarations that no recorded resource
names, so it gives each of them a handler of its own and resolves them
concurrently.
The handler trait gains no method for this.
A declaration can resolve to several resources or to none, so each handler
returns a list.

The file handler applies an exclude pattern to the patterns it holds itself.
The exclude declarations are therefore added to the handler of every file
declaration that is resolved.

> [!TIP]
> [RFD 015] redesigns the handler trait and shows `Vec<Attachment>` as its
> return type.
> Handlers return `Vec<Resource>` since Phase 2 of this RFD, so the redesigned
> trait returns it as well.

### Provider delivery

Each provider handles attachments in its request building today: it receives
them as `ThreadParts::attachments` and prepends them to the first user message.
With resources in the user message, a provider renders the resources of each
`ChatRequest` in that request's message, in the form it uses for attachments
today.
The resources come before the request's text, as attachments precede the text of
the first message today.
Anthropic recommends that order, with documents above the question ([long
context prompting][anthropic-long-context]).
The stored layout puts the text first; the order within a request is the
provider's.

- **Anthropic:** One `document` block per resource, titled with the resource's
  `name`, followed by a `MessageContent::Text` for the user's query.
  A PDF and an image keep the forms they have today.
  The cache breakpoint on the last attachment of the first message goes away
  with that block: resources are cached with the message history.
- **The other providers:** The XML `<documents>` wrapper they build with
  `text_attachments_to_xml`, once per request that has text resources, and their
  current handling of binary resources.

`Thread` and `ThreadParts` lose the `attachments` field.

`LlmInquiryBackend` carries its own copy of the attachments today and counts
their size in its fixed overhead.
It reads the resources from the requests of the stream it clones instead, so an
inquiry sees the context the turn sees.

Two other readers of a conversation treat resources in their own way:

- **Title generation** leaves resources out of its request.
  A title describes what was said, and fitting a request to the context window
  drops the oldest events first, so the opening request would be dropped to make
  room for its own attachments.
- **The context-window estimate** counts the text of a request's resources with
  that request, where it counted attachments as fixed overhead.

> [!TIP]
> [RFD 143] delivers a request's resources through each provider's content
> mapping, the mapping it applies to the blocks of a tool result.
> Providers without a document form then deliver named, fenced text in place of
> the XML wrapper, and `text_attachments_to_xml` is removed.

> [!TIP]
> [RFD 135] synthesizes transient resources at request-build time:
> `Thread::into_parts` converts each recorded `Decision` event into a `Resource`
> on its turn's first `ChatRequest`, so providers that read resources from
> `ChatRequest` events render decisions without decision-specific code.

## Drawbacks

- **Breaking change to the handler trait.** All handlers must be updated to
  return `Resource` instead of `Attachment`.
  Because handlers are internal and [RFD 015] is already redesigning the trait,
  this is acceptable.
- **Breaking change to provider implementations.** Every provider's request
  building changes because attachments arrive on `ChatRequest` events instead of
  in a separate `Vec`.
- **An older build cannot load a conversation that has attached resources.** It
  reports a type error on `content`, which does not say that a newer `jp` wrote
  the file.
- **A snapshot goes stale.** Users accustomed to attachments always showing the
  latest content will find that attached files are frozen at attachment time.
  A `cmd://date` attachment tells the model the day the conversation started,
  for as long as the conversation runs.
  Attaching the resource again updates it, and [Future Work](#future-work) names
  a setting that does so without the user.
- **Re-attaching an existing URI creates duplicate content.** The conversation
  then contains two snapshots.
  If the content has not changed, [RFD 067] deduplication avoids wasting tokens;
  if the content has changed, both versions remain, which lets the LLM see the
  evolution at the risk of confusion.
- **Snapshots sit inline in `events.json`.** Until [RFD 066], the file holds the
  content of every attached resource.
- **A pattern is resolved once.** A file that starts matching a declared glob
  pattern or directory later is not attached until the user attaches the pattern
  again.
  Today it is picked up on the next invocation.
- **A declaration that resolves to nothing is resolved on every invocation**,
  until it yields a resource.
- **The declaration URL decides what is resolved.** If a release changes what
  `Handler::canonical` returns for a declaration, no recorded resource names the
  new URL, and the declaration is resolved once more.

## Alternatives

### Keep attachments at turn 0, add metadata

Leave the insertion point at the first user message, but add URI and MIME type
to `Attachment` so deduplication works without refactoring providers.

**Rejected because:** Adding a resource at turn 30 still modifies turn 0, which
invalidates the cache for the entire conversation and, on Claude models with
preserved thinking, the reasoning in it.
Fixing the insertion point is a primary motivator for this RFD, not just adding
metadata.

### Separate `AttachmentResolved` event type

Add an `EventKind::AttachmentResolved` variant to record when attachment content
is delivered, instead of embedding resources in `ChatRequest`.

**Rejected because:** `EventKind` follows a request/response pattern, and
`AttachmentResolved` has no request counterpart.
It would also require special handling in `is_provider_visible()` and in every
provider's event conversion logic.
Embedding resources in `ChatRequest` is simpler and matches how providers
already process user messages.

### A separate `resources` field in the stored event

Store resources in an optional `resources` field beside `content`, the way
`schema` is stored.

**Rejected because:** `ChatRequest` ignores fields it does not know.
A build without this RFD would load a request that has `resources` and drop the
field when it writes the conversation back.
The snapshot is lost without an error, and the next query from a newer build
resolves the attachment again, at a later turn and possibly with other content.

### Identify a declaration by the URI of its resource

Treat a declaration as attached when a recorded resource has the declaration's
own URI, and give files absolute `file:///` URIs.

**Rejected because:** A declaration and its resources are not one to one.
A Bear search yields `bear://get/<id>` resources, so the search would run and
record every note again on each invocation, and a pattern has no single URI at
all.
An absolute file URI also differs between two checkouts of one workspace, so a
conversation continued from a second checkout would resolve its files again.

### Refresh changed resources automatically

Resolve every declared attachment on each invocation, and record a new snapshot
in the current `ChatRequest` when the content differs from the last one.

**Deferred because:** A new snapshot at the newest turn changes no earlier
message, so it costs neither the cache nor replayed reasoning.
It does add a copy to every turn for a resource that changes on every
invocation, such as command output with a timestamp, so it has to be chosen per
declaration.
That setting is [Future Work](#future-work).

### Use a JP-specific resource type instead of MCP alignment

Define a custom resource model optimized for JP without regard for MCP
compatibility.

**Rejected because:** MCP already standardizes the right primitives for resource
identity (URIs, MIME types, annotations).
Adopting MCP's model lets MCP tool responses and attachment resources share the
same type, enabling [RFD 067] deduplication across both without a translation
layer.

## Non-Goals

- **Attaching by the assistant.** This RFD covers attachments the user declares.
  [RFD 145] adds a tool with which the assistant attaches.
- **Automatic resource refresh.** JP does not re-resolve attached resources or
  check for staleness; a snapshot is refreshed by attaching the resource again.
- **Resource deduplication logic.** This RFD establishes the shared identity
  model (`Resource`, canonical URIs, MIME types); [RFD 067] defines the
  deduplication algorithm.
- **Handler trait redesign.** [RFD 015] redesigns the handler trait structure.
  This RFD changes the return type from `Attachment` to `Resource`.
- **Attachment config syntax changes.** The `conversation.attachments` config
  field and `--attach` CLI flag are unchanged; only resolution timing and
  placement change.
- **Storing payloads outside `events.json`.** [RFD 066] defines it.
- **The content mapping.** [RFD 143] defines one delivery form per provider for
  a block, whichever message it sits in.

## Future Work

- **A refresh setting on a declaration.** A declaration could ask to be resolved
  on every invocation, with a new snapshot recorded in the current request only
  when the content differs from the last one.
  A date attachment would then follow the day, and a declared pattern would pick
  up files that start matching it.
  The snapshot could be the full content or a diff against the last one.
- **Telling the assistant that a snapshot is stale.** JP could compare a
  declared attachment with its last snapshot at the start of a turn and tell the
  assistant that it changed ([RFD 011]), leaving the decision to attach again to
  the assistant.
- **Keeping attachments through a summary.** An option on `jp conversation
  compact` could summarize a range of turns while keeping its attached resources
  in the LLM's view.

## Risks and Open Questions

### One file under two URIs

A declaration URL and a file's resource URI are computed from the path as
written.
A file reached through a symlink, or spelled in another case on a
case-insensitive filesystem, gets a second URI.
For the resolution logic that costs a duplicate snapshot at worst: no
declaration is resolved on every invocation because of it, and none is skipped.
[RFD 067] matches resources by URI, so it does not deduplicate the two.

### Interaction with conversation compaction

Compaction can remove an attached resource from the LLM's view when a summary
replaces the turn that holds it ([RFD 064]).
The summarizer reads the resource as part of that turn, and the LLM then reads
the summary.

The resource still names its declaration in the stored stream, so the
declaration is not resolved again.
This is intended because the user chose to compact that turn.
Removing the compaction puts the resource back in the view, and an explicit
`--attach` records a new snapshot.

> [!TIP]
> [RFD 147] adds a resource policy to compaction.
> It replaces a resource with a placeholder that keeps its URI, MIME type, and
> size, in a user message or in a tool call response.

### Migration of existing conversations

Existing conversations have no resources recorded on their requests: attachments
were prepended to turn 0 without being stored.
If the conversation config still declares those attachments, no recorded
resource names them, and the resolution logic resolves them on the next turn.
The first message of that conversation's requests loses its attachments at the
same time, which changes the start of the request once.
The conversation keeps working: the prompt cache is rebuilt, and on Claude
models with preserved thinking the earlier reasoning is omitted from subsequent
requests.

## Implementation Plan

Phases 1 to 3 are implemented (T-24t2b2p).
Phase 4 is open.

### Phase 1: The shared `Resource` type

Use `Resource` from `jp_content` ([RFD 149]) in `jp_attachment` and
`jp_conversation`.
This RFD defines no type of its own.

This phase introduces no behavioral changes.
Depends on [RFD 149] Phase 1.

### Phase 2: Handler return type migration

Update the handler trait to return `Vec<Resource>` instead of `Vec<Attachment>`,
and update all built-in handlers to produce resource URIs.
Providers keep reading `ThreadParts::attachments`, filled from the resources.

Depends on Phase 1 and can be merged independently.

### Phase 3: Resources on chat requests

Add `resources: Vec<Resource>` to `ChatRequest`, and read and write both stored
forms of `content`.
Before the type changes, add fixtures of requests as they are stored today, with
tests that they load and are written back byte for byte.

Implement the resolution logic, with the merged and the explicit set of
declarations, and record the resolved resources on the current `ChatRequest`,
each naming the declarations it was resolved for.
Test a declaration that resolves to several resources, one that resolves to
none, and a conversation continued from a second checkout.
Update `build_thread` and `register_attachment` to use it instead of building a
separate `Vec<Attachment>`.

Update all providers to render the resources of each `ChatRequest` in its
message, and remove `attachments` from `Thread` and `ThreadParts`.
Read the inquiry backend's resources from its stream.
The providers move in the same phase as the recording: a request that records
its resources no longer fills the list the providers read today.

Done when a conversation with a `cmd://date` attachment, continued on a later
day, sends a first user message identical to the one it sent on the first day.

Depends on Phase 2.

### Phase 4: Remove `Attachment` type

Once all consumers have migrated to `Resource`, remove `Attachment`,
`AttachmentContent`, and related code from `jp_attachment`, and update the
crate's public API to use `Resource` terminology.

Depends on all previous phases.

## References

- [MCP Resources Specification (2025-11-25)][MCP Resources]: Defines resource
  URIs, content types, annotations, and URI schemes.
  The `Resource` type in this RFD follows MCP's resource content format with JP
  extensions.
- [MCP Tools][MCP Tools]: Defines typed content blocks for tool responses.
- [Prefix checks on thinking blocks][anthropic-prefix]: How Claude models with
  preserved thinking validate what precedes a replayed thinking block.
- [RFD 011: System Notification Queue][RFD 011]: Future path for telling the LLM
  about stale resources.
- [RFD 015: Simplified Attachment Handler Trait][RFD 015]: Redesigns the handler
  trait to stateless `validate`/`resolve`.
  This RFD changes the return type and adds resolving selected declarations; RFD
  015 changes the trait structure.
  Both can proceed independently.
- [RFD 058: Typed Content Blocks for Tool Responses][RFD 058]: Defines the
  format tools write, including `resource` blocks.
- [RFD 064: Non-Destructive Conversation Compaction][RFD 064]: The compacted
  view, which the resolution logic does not read.
- [RFD 066: Content-Addressable Blob Store][RFD 066]: Stores resource content
  outside `events.json`.
- [RFD 067: Resource Deduplication for Token Efficiency][RFD 067]: Defines
  deduplication logic that depends on the shared identity model (canonical URIs,
  checksums) established by this RFD.
- [RFD 105: Mid-Conversation Operator Directives][RFD 105]: Keeps `system` and
  `tools` unchanged across configuration changes.
  This RFD does the same for the first user message.
- [RFD 149: Shared Content Model][RFD 149]: Defines `Resource`, where content
  sits, and the MCP-compatible superset rule.
- [RFD 143: Content Blocks in the Conversation Stream][RFD 143]: Defines the
  content mapping that later delivers a request's resources.
- [RFD 144: Stored Conversation Format Compatibility][RFD 144]: The rules the
  stored form of a request follows.
- [RFD 145: Built-in add_attachment Tool][RFD 145]: The tool with which the
  assistant attaches.
- [RFD 147: Resource Compaction Policy][RFD 147]: How compaction treats a
  recorded resource.

[MCP Resources]: https://modelcontextprotocol.io/specification/2025-11-25/server/resources.md
[MCP Tools]: https://modelcontextprotocol.io/specification/2025-11-25/server/tools.md
[RFD 011]: 011-system-notification-queue.md
[RFD 015]: 015-simplified-attachment-handler-trait.md
[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 067]: 067-resource-deduplication-for-token-efficiency.md
[RFD 105]: 105-mid-conversation-operator-directives.md
[RFD 135]: 135-jp-decide.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 145]: 145-built-in-add_attachment-tool.md
[RFD 147]: 147-resource-compaction-policy.md
[RFD 149]: 149-shared-content-model.md
[anthropic-long-context]: https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices#long-context-prompting
[anthropic-prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
