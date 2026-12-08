# RFD 143: Content Blocks in the Conversation Stream

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Requires**: [RFD 149], [RFD 066], [RFD 144], [RFD 065]
- **Extends**: [RFD 109]
- **Required by**: [RFD 058], [RFD 148]
- **Summary**: Records the content blocks a tool returned in `ToolCallResponse`
  and delivers content through one provider mapping per adapter.

## Summary

This RFD changes `ToolCallResponse` to record the ordered content blocks a tool
returned, in place of one string.
Every block kind is kept, and payloads are stored through the blob store.
Each provider adapter delivers content through one mapping, which treats a block
the same way in a tool result and in a user message, and names each block it
cannot deliver.

## Motivation

A tool result reaches the MCP Host as ordered, typed content ([RFD 109]).
The Host then flattens it: `executor::response()` in `jp_cli` calls
`ToolResult::to_text()` and records one string.

| Block in the tool's result    | What the conversation records          |
| ----------------------------- | -------------------------------------- |
| Text                          | The text                               |
| Resource holding text         | The text, without its URI or MIME type |
| Resource holding bytes        | Its URI                                |
| Image, audio, resource link   | Nothing                                |
| `structured_content`, `_meta` | Nothing                                |

[RFD 109] named this the compatibility projection and kept it until conversation
storage could hold more.
It has three costs:

- **The model is not told what was dropped.** A result that holds only an image
  becomes an empty string, which reads the same as a tool that returned nothing.
- **The record differs from what was delivered.** When the Host records a result
  unedited, the caller of the MCP call receives the tool's full result.
  For a call an external agent submits, as in the Anthropic ACP flow ([RFD
  110]), the agent sees content the conversation never records, and the next `jp
  query` replays the turn without it.
- **Work that needs typed stored responses is blocked.** Audience filtering
  ([RFD 094]) reads annotations on stored blocks, resource deduplication ([RFD
  067]) matches stored resource blocks, image delivery ([RFD 148]) needs a
  stored image, and truncation ([RFD 115]) drops non-text content because the
  stored form cannot hold it.

## Design

### What the user sees

A tool that returns only text behaves as it does today.

For other content, the terminal and `jp conversation print` show one line per
block, and the assistant reads the same line where it read nothing before:

```txt
[image: image/png, 1.2 MB]
```

A resource that holds text reaches the assistant with its name or URI, where it
was bare text before: as a document on Anthropic, and as fenced text on other
providers.

### The recorded response

```rust
// jp_conversation::event
pub struct ToolCallResponse {
    /// ID matching the corresponding `ToolCallRequest`.
    pub id: String,
    /// What the tool returned, in order.
    pub content: Vec<ContentBlock>,
    /// Whether the tool reported a failure.
    pub is_error: bool,
    /// Structured data supplied by the tool alongside its content.
    pub structured_content: Option<Value>,
    /// Result-level MCP metadata, such as `computer.jp/error`.
    pub metadata: Option<Map<String, Value>>,
}
```

`ContentBlock` is the type [RFD 149] defines, so a response holds text, images,
audio, resources, and resource links, with their annotations and metadata.
It cannot hold a question, because [RFD 149] takes questions out of content.

The Host records a result as it arrived: `executor::response()` maps content one
to one and no longer flattens.

### Stored format

`content` has two forms.

A response is written in the **string form** when it is one text block with no
MIME type, annotations, or metadata, and it carries no `structured_content` and
no `_meta`.
This is the form every stored response has today:

```json
{
  "type": "tool_call_response",
  "id": "call_1",
  "content": "<base64 text>",
  "is_error": false
}
```

Every other response is written in the **array form**, with the content blocks
[RFD 149] defines:

```json
{
  "type": "tool_call_response",
  "id": "call_2",
  "content": [
    {
      "type": "text",
      "text": "<base64 text>"
    },
    {
      "type": "image",
      "mimeType": "image/png",
      "data": {
        "$blob": "a1b2c3d4e5f67890...",
        "size": 1204331
      }
    }
  ],
  "is_error": false
}
```

The string form is the short form of an array that holds one plain text block,
and a reader treats the two alike.
It keeps the common case readable and editable by hand in `events.json`.
Anthropic's API uses the same union for the same data: the content of a
`tool_result` is a string or a list of blocks.

- The payload fields are a string-form `content`, the `text` of a text block or
  a text resource, and the binary fields `data` and `blob`.
  [RFD 066] stores the payloads its rules select as blobs, by default any
  payload over 4 KiB, so on disk any of them can hold a reference in place of
  its value.
- Inline text keeps the at-rest base64 encoding it has today.
  String values inside `structured_content` and `_meta` are encoded the way tool
  call arguments are.
- `structured_content` and `_meta` are written when the tool supplied them.

### Compatibility

**Existing conversations need no migration.** Every response stored today is a
valid string-form response.
A new build loads it as one text block, sends providers the same text, and
writes it back in the string form, so saving an existing conversation leaves its
stored responses as they were.
The one change to existing data is the one [RFD 066] defines: a payload takes
the form its rules select the next time its conversation is written, which by
default moves a payload over 4 KiB to the blob store.

**An older build refuses what it cannot represent.**

| A conversation holds                        | A build without this RFD                    |
| ------------------------------------------- | ------------------------------------------- |
| Only string-form responses, stored inline   | Loads and saves it as before                |
| An array-form response, or a blob reference | Fails to load it: `content` is not a string |

The failure is intended.
A build that does not know about non-text blocks, `structured_content`, or
`_meta` never loads a response that has them, so it cannot write the
conversation back without them.
This is why a response with `structured_content` or `_meta` takes the array form
even when its content is one plain text block.
`jp_conversation::patch` holds overlays to the same rule: a build that meets
something it does not know fails the load instead of skipping it.

The array form is a required addition under [RFD 144], named `response-blocks`.
A conversation that holds an array-form response names `response-blocks` in a
`format` entry, and a build that reads `format` entries reports the missing
requirement by name.
A build from before [RFD 144] reports the type error in the table.

Failing to load does not damage the conversation.
Workspace sanitization ([RFD 052]) checks only that each stream entry has a
`timestamp` and a `type`, so the conversation is not moved to `.trash/`, and a
build that cannot load a stream cannot rewrite it.

**Plugins see the same two forms** through `read_events`.
A plugin that reads `content` as a string keeps working for string-form
responses, and finds no text in an array-form response until it is updated.

### The text projection

`ToolCallResponse::text()` gives a response as text.
Blocks contribute in order, joined by a blank line:

- A text block contributes its text.
- A resource holding text contributes that text.
- Any other block contributes a placeholder.

A **placeholder** is one line of text that stands in for content its reader does
not receive:

| Block                  | Placeholder                                              |
| ---------------------- | -------------------------------------------------------- |
| Image                  | `[image: image/png, 1.2 MB]`                             |
| Audio                  | `[audio: audio/wav, 3.4 MB]`                             |
| Resource holding bytes | `[resource: file:///project/logo.png, image/png, 24 KB]` |
| Resource link          | `[resource link: file:///project/report.pdf]`            |

A payload whose blob is not on this machine is a placeholder as well, in the
projection and in the content mapping.
[RFD 066] defines it and keeps the reference in the stored event.

The readers that need a response as one string use the projection: conversation
search, turn summaries, title generation, the terminal renderer, the result
editor, and the limits of [RFD 115].

### The content mapping

Each provider adapter has one **content mapping**: a function from a content
block, and the position it sits in, to what the provider receives.
A position is a user message or a tool result.

The mapping follows one rule: a block is delivered in the provider's native form
for its kind where the provider has one, and in a form JP defines where it has
none.

| Block                 | The provider receives                                           |
| --------------------- | --------------------------------------------------------------- |
| Text                  | The text                                                        |
| Resource holding text | The provider's document form; the text layout where it has none |
| Any other block       | The native form its RFD adds; a placeholder where there is none |

The mapping does not depend on how a block arrived.
A text file reaches the model in the same form whether the user attached it or a
tool returned it.
The position decides only what the provider accepts there, and a block the
provider does not accept in a position takes the form JP defines.

Binary resources are the exception for now.
Adapters already deliver some attached binary content natively: a PDF as a
`document` on Anthropic and as a file on OpenAI, and any binary file inline on
Google.
Those forms stay in the user-message position (Phase 5).
In a tool result a binary resource is a placeholder until an RFD adds its native
form there.

#### A resource holding text

| Adapter            | The provider receives                                      |
| ------------------ | ---------------------------------------------------------- |
| Anthropic          | A `document` block, titled with the resource's name or URI |
| The other adapters | The text layout                                            |

Anthropic accepts `document` blocks in a user message and in the content of a
`tool_result` ([Anthropic tool results]).
It is how the Anthropic adapter delivers an attached text file today.

The **text layout** is a line that names the resource, by its name or its URI,
followed by its text in a code fence:

````txt
src/main.rs
```
fn main() {}
```
````

The fence is longer than any run of backticks in the text, so text that holds a
code fence of its own cannot close it.
[RFD 058] adds a language tag to the fence.

The other adapters wrap attached text in an XML `<documents>` block today.
Phase 5 replaces it with the text layout when it moves attachments onto the
mapping.

A resource can carry `formatted` text: a presentation supplied by whatever
produced the resource.
The mapping delivers it as written, in place of the resource's text: as the
content of the `document` block on Anthropic, and as it is, without the name
line and the fence, on the other adapters.

#### Other blocks

The RFD for a block kind adds its native form to the mapping; [RFD 148] adds
images.
[RFD 065] records the user's attachments as blocks of the user message, and
Phase 5 moves them onto the mapping, in the user-message position.

A response made only of text blocks maps to the string it is today, so provider
requests for existing conversations do not change and their prompt caches stay
valid.

### Review, edits, and delivery

The Host's result modes work on text:

| Case                                                              | Recorded content                                                |
| ----------------------------------------------------------------- | --------------------------------------------------------------- |
| Recorded unedited                                                 | The tool's blocks                                               |
| Edited under `result = "edit"`                                    | The edited text as one text block, then the blocks without text |
| Written by the Host (denied, skipped, lost call, rejected result) | One text block                                                  |
| Truncated ([RFD 115])                                         | Text truncated from the end; non-text blocks preserved          |

The editor holds the response's text, without placeholders.
The limits of [RFD 115] measure text, as they do today.

The delivered result equals the recorded one.
When the Host changes a response, the MCP result delivered to the caller is
rebuilt from the recorded blocks, where today it is rebuilt from the recorded
text.
An unedited response delivers the tool's result, which is what was recorded.

### Compaction

The policies of [RFD 064] keep their meaning:

- Stripping a response replaces its content with one text block holding the
  status line it gets today.
- Omitting a tool call removes the request and the response.
- The size an `over` threshold compares is the response's text plus the sizes of
  its binary payloads, which a blob reference carries without a read.

### Fan-out

A fanned-out call ([RFD 117]) folds its operations into framed text.
The fold uses each operation's text projection, so a block without text appears
in its section as a placeholder.

### Other readers

- **Command plugins** receive both forms through `read_events`.
  `serve-web` reads `content` as a string and learns the array form with this
  RFD.
- **`jp_ffi`** loads responses through `jp_conversation` and displays the text
  projection.

## Drawbacks

- **`content` has two forms, permanently.** Every reader of a serialized
  response handles a string and an array.
- **An older build cannot load a conversation that holds non-text content or a
  blob reference.** A build from before [RFD 144] reports a type error on
  `content`, which does not say that a newer `jp` wrote the file.
- **The type change is wide.** Every provider adapter moves to the content
  mapping, every reader of a response's text moves to the projection, and most
  constructions of a `ToolCallResponse` are in tests.
- **Some MCP tools read differently to the model.** A text resource was bare
  text and arrives as a document on Anthropic and as named, fenced text
  elsewhere; a binary resource was its URI and becomes a placeholder; an image,
  an audio clip, or a resource link was nothing and becomes a line.
- **An edit loses structure.** After an edit, a text resource is plain text
  without its URI.
- **Attached text reads differently on adapters without a document form.** It
  arrives as named, fenced text where it was an XML `<documents>` block.
- **`structured_content` is stored and nothing reads it.**

## Alternatives

### A narrower stored type

A small enum of the block kinds JP acts on.
[RFD 149] rejects it: it is a second vocabulary that later RFDs grow back toward
`ContentBlock`.

### Keep the string and add a field for other blocks

`content` stays a string and a second field holds non-text blocks, so readers of
the old shape keep working.
Rejected because the order between text and other blocks is lost, and two fields
describe one result.

### Always write the array form

One written form is simpler for a reader of new data.
Rejected because a reader has to accept the string form anyway, for every
conversation that exists.
Writing only arrays would also rewrite every stored response the first time a
new build saves a conversation, break each plugin that reads `content` as a
string, and make every conversation unreadable to an older build whether or not
it holds anything new.

### Convert existing conversations once

A migration command could rewrite every conversation into the array form, and
the reader could then drop the string form.
Rejected because conversations live in more places than one command reaches:
other checkouts, other machines, and Git history.
The reader needs the string form regardless.

### Record only the kinds JP acts on

Rejected because the record would still differ from what was delivered, and [RFD
149] says to carry what MCP defines.

### The text layout on every provider

Fenced text everywhere gives every model the same view of a resource.
Rejected for a provider that has a document form.
There the text is a field of the request, so no delimiter can collide with the
content, the name travels as a title, and what the provider builds on the form,
such as citations on Anthropic, stays possible.
[RFD 148] makes the same choice for images.

### Keep the XML form where there is no document form

The adapters without a document form wrap attached text in an XML `<documents>`
block today.
Rejected because it would be a third form for one kind of content, alongside the
document block and the fenced text that file tools return, and because an XML
wrapper has to escape its content or wrap it in CDATA.

## Non-Goals

- **Native delivery of non-text content.** Each kind has its own RFD; [RFD 148]
  covers images.
- **The format local tools write.** [RFD 058] defines it.
  Until then, local commands return text.
- **Recording the user's attachments.** [RFD 065] records them as blocks of the
  user message, in the same two forms of `content`.
  This RFD delivers them through the content mapping.
- **Language tags for fenced resources, and deduplication.** [RFD 058] and [RFD
  067] define them.
- **Carrying non-text blocks through a fan-out fold.**

## Risks and Open Questions

- **Removing a block during review.** Under `result = "edit"` the user edits
  text and cannot drop an image; rejecting the result is the only way.
  Whether the editor should let a block be removed is open.
- **Placeholder wording.** Placeholders are computed, not stored, so the wording
  can change, and changing it alters requests for conversations that have such
  blocks.
- **`structured_content` has no size limit.** [RFD 115] measures text.
  A limit for structured content is open.
- **Addresses into `content`.** Anything that addresses a response's `content`
  as one string has to handle the array form as well.
- **Native form or one layout everywhere.** Which form a model reads better is
  not measured, and neither is a long session that holds hundreds of `document`
  blocks.
  The form is computed for each request and never stored, so an adapter can
  change it at the cost of one prompt cache rebuild per conversation.
  The Anthropic adapter moves to the text layout if such a session shows a model
  handling file content worse as documents than as fenced text.

## Implementation Plan

### Phase 1: The recorded type

Change `ToolCallResponse` to hold content blocks, read and write both stored
forms, add `text()`, and move every reader to it.
The Host still records one text block, so every response is still written in the
string form.

Before the type changes, add fixtures of responses as they are stored today, a
success and a failure, with tests that pin three things: they load, they produce
the same provider payloads and terminal output, and they are written back byte
for byte.

Depends on [RFD 149] Phase 2.
This phase can be merged independently.

### Phase 2: Payload fields

Declare the response's payload fields to the payload visitor of [RFD 066], and
count payload sizes in compaction.

Depends on Phase 1 and [RFD 066] Phase 3.

### Phase 3: Record what tools return

Map results one to one in `executor::response()`, add placeholders to the
projection, apply the review, edit, and truncation rules, and rebuild delivered
results from recorded blocks.
Add the content mapping to each provider adapter: the `document` form in the
Anthropic adapter, the text layout in the others, and `formatted` text in both.
Let the tool result content in `async-anthropic` hold blocks, which the
`document` form needs in a tool result.
Show blocks without text in the terminal and in `jp conversation print`.
Write the `response-blocks` requirement ([RFD 144]) with the first array-form
response.

Depends on Phase 2, so that the payloads of recorded blocks go through the blob
store from the first response that holds them.

### Phase 4: Other readers

Teach `serve-web` and the `jp_ffi` display the array form.

Depends on Phase 1.

### Phase 5: Attached resources

Map the resources of a chat request through the content mapping, in the
user-message position, in place of each adapter's own attachment rendering.
Remove `text_attachments_to_xml`.
This changes the user messages of running conversations that hold attached text
on adapters without a document form, once.

Carry the native forms an adapter has today for attached binary content into the
mapping unchanged, in the user-message position.
A fixture of a request with an attached PDF, taken before the move, pins that
the request is the same after it.

Depends on Phase 3 and [RFD 065] Phase 3.

## References

- [RFD 052]: Workspace sanitization.
- [RFD 058]: The tool output format.
- [RFD 064]: Compaction policies.
- [RFD 065]: The user's attachments, as blocks of the user message.
- [RFD 066]: The blob store.
- [RFD 067]: Resource deduplication, which reads stored resource blocks.
- [RFD 094]: Audience filtering, which reads annotations on stored blocks.
- [RFD 109]: The JP MCP Server and the Host projection this RFD replaces.
- [RFD 110]: The Anthropic ACP flow.
- [RFD 115]: Bounded tool output.
- [RFD 117]: Tool call fan-out.
- [RFD 148]: Images in tool call responses.
- [RFD 149]: The content types.
- [RFD 144]: Stored format compatibility, and the `format` entry.
- [Anthropic tool results]: `document` blocks in the content of a tool result.

[Anthropic tool results]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls
[RFD 052]: 052-workspace-data-store-sanitization.md
[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 067]: 067-resource-deduplication-for-token-efficiency.md
[RFD 094]: 094-built-in-tell_user-tool-for-mid-turn-user-addressed-messages.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 110]: 110-anthropic-subscription-queries-via-acp.md
[RFD 115]: 115-bounded-tool-output.md
[RFD 117]: 117-transparent-tool-call-fan-out.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 148]: 148-images-in-tool-call-responses.md
[RFD 149]: 149-shared-content-model.md
