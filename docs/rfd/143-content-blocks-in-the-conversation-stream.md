# RFD 143: Content Blocks in the Conversation Stream

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Requires**: [RFD 149], [RFD 066], [RFD 144], [RFD 065]
- **Extends**: [RFD 109]
- **Required by**: [RFD 058], [RFD 148]
- **Summary**: Records tool content blocks in `ToolCallResponse` and delivers
  them through one content mapping per provider adapter.

## Summary

`ToolCallResponse` records the ordered content blocks returned by a tool instead
of a single string.
Every block kind is preserved, and payloads are stored through the blob store.
Each provider adapter delivers content through one content mapping that handles
blocks identically in tool results and user messages, substituting a one-line
placeholder for any block the provider cannot accept.

## Motivation

A tool result reaches the MCP Host as ordered, typed content ([RFD 109]).
The Host then flattens it: `executor::response()` in `jp_cli` calls
`ToolResult::to_text()` and records a single string.

| Block in tool result          | What the conversation records          |
| ----------------------------- | -------------------------------------- |
| Text                          | The text                               |
| Text resource                 | The text, without its URI or MIME type |
| Binary resource               | Its URI                                |
| Image, audio, resource link   | Nothing                                |
| `structured_content`, `_meta` | Nothing                                |

[RFD 109] introduced this flattening as a temporary compatibility projection
until conversation storage could hold typed blocks.
It has three costs:

- **The model is not told what was dropped.** A result containing only an image
  becomes an empty string, which is indistinguishable from a tool returning
  nothing.
- **The record differs from what was delivered.** When the Host records a result
  unedited, the MCP caller receives the full tool result.
  For calls submitted by an external agent, such as in the Anthropic ACP flow
  ([RFD 110]), the agent receives content that the conversation never records,
  and the next `jp query` replays the turn without it.
- **Features that depend on typed responses are blocked.** Audience filtering
  ([RFD 094]) reads annotations on stored blocks, resource deduplication ([RFD
  067]) matches stored resource blocks, image delivery ([RFD 148]) needs a
  stored image, and truncation ([RFD 115]) drops non-text content because the
  stored form cannot hold it.

## Design

### What the user sees

A tool that returns only text shows no placeholders in the terminal and sends
plain text to providers.

For non-text content, the terminal and `jp conversation print` display one
placeholder line per block, and the assistant receives the same placeholder line
when a provider has no native form for that block:

```txt
[image: image/png, 1.2 MB]
```

A text resource reaches the assistant with its name or URI: as a native
`document` block on Anthropic, and as named, fenced text on other providers.

### The recorded response

```rust
// jp_conversation::event
pub struct ToolCallResponse {
    /// ID matching the corresponding `ToolCallRequest`.
    pub id: String,
    /// Ordered content blocks returned by the tool.
    pub content: Vec<ContentBlock>,
    /// Whether the tool reported a failure.
    pub is_error: bool,
    /// Structured data supplied by the tool alongside its content.
    pub structured_content: Option<Value>,
    /// Result-level MCP metadata, such as `computer.jp/error`.
    pub metadata: Option<Map<String, Value>>,
}
```

`ContentBlock` (defined in [RFD 149]) holds text, images, audio, resources, and
resource links, along with their annotations and metadata.
It cannot hold questions, which are separate from content blocks ([RFD 149]).

The MCP Host records each tool result as received, mapping content blocks one to
one in `executor::response()` without flattening.

### Stored format

`content` has two serialized forms.

A response is written in the **string form** when it consists of a single plain
text block (no MIME type, annotations, or metadata) and carries neither
`structured_content` nor `_meta`:

```json
{
  "type": "tool_call_response",
  "id": "call_1",
  "content": "<base64 text>",
  "is_error": false
}
```

Every other response is written in the **array form**, using the `ContentBlock`
serialization from [RFD 149]:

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

The string form is shorthand for a single-element plain text array, and readers
deserialize both into `Vec<ContentBlock>`.
This keeps the common case readable and hand-editable in `events.json`.
Anthropic's API uses the same union for `tool_result` content: either a string
or an array of blocks.

- The payload fields are a string-form `content`, the `text` field of a text
  block or text resource, and the binary `data` and `blob` fields.
  The blob store ([RFD 066]) externalizes eligible payloads (over 4 KiB by
  default), replacing the inline value on disk with a blob reference.
- Inline text uses at-rest base64 encoding.
  String values inside `structured_content` and `_meta` use the same encoding as
  tool call arguments.
- `structured_content` and `_meta` are serialized when present.

### Compatibility

#### Existing conversations

Existing conversations require no migration.
Every existing stored response is a valid string-form response.
Newer versions of `jp` load it as one text block, send providers the same text,
and write it back in string form, leaving stored responses unchanged on save.
The only change when saving an existing conversation comes from the blob store
([RFD 066]), which moves payloads over 4 KiB to blobs by default.

#### Older versions of `jp`

Older versions of `jp` refuse conversations they cannot represent:

| Conversation contents                       | Older version of `jp`                     |
| ------------------------------------------- | ----------------------------------------- |
| Only string-form responses, stored inline   | Loads and saves as before                 |
| An array-form response, or a blob reference | Fails to load (`content` is not a string) |

This failure is intentional.
A version of `jp` that does not understand non-text blocks,
`structured_content`, or `_meta` cannot load a response containing them, so it
cannot rewrite the conversation without them.
For this reason, a response with `structured_content` or `_meta` uses the array
form even when its content is a single plain text block.
`jp_conversation::patch` enforces the same rule for overlays: encountering an
unknown format fails the load instead of skipping it.

The array form is a required format feature under [RFD 144], named
`response-blocks`.
A conversation containing an array-form response declares `response-blocks` in a
`format` entry, so versions of `jp` that support `format` entries report the
missing feature by name.
Versions from before [RFD 144] report the type error shown in the table.

A load failure does not corrupt or discard the conversation.
Workspace sanitization ([RFD 052]) checks only that each stream entry has a
`timestamp` and a `type`, so the conversation is not moved to `.trash/`, and a
version of `jp` that fails to load a stream cannot overwrite it.

#### Plugins

Plugins receive both forms through `read_events`.
A plugin that reads `content` as a string continues to work on string-form
responses and finds no text in array-form responses until updated.

### The text projection

`ToolCallResponse::text()` renders a response as a single string.
Blocks contribute in order, separated by a blank line:

- A text block contributes its text.
- A text resource contributes its text.
- Any other block contributes a placeholder.

A **placeholder** is a single line of text standing in for unsupported or
unavailable content:

| Block           | Placeholder                                              |
| --------------- | -------------------------------------------------------- |
| Image           | `[image: image/png, 1.2 MB]`                             |
| Audio           | `[audio: audio/wav, 3.4 MB]`                             |
| Binary resource | `[resource: file:///project/logo.png, image/png, 24 KB]` |
| Resource link   | `[resource link: file:///project/report.pdf]`            |

When a referenced blob is missing locally, both the text projection and the
content mapping emit the missing-blob placeholder defined in [RFD 066], leaving
the stored blob reference intact.

Consumers that need a response as a single string use this projection:
conversation search, turn summaries, title generation, the terminal renderer,
the result editor, and the size limits of [RFD 115].

### The content mapping

Each provider adapter implements a single **content mapping** that converts a
content block and its position (user message or tool result) into the provider's
wire format.

The mapping follows one rule: deliver a block in the provider's native form when
the provider supports one, and fall back to JP's text format otherwise.

| Block           | Provider wire format                                            |
| --------------- | --------------------------------------------------------------- |
| Text            | The text                                                        |
| Text resource   | The provider's native document form, or the text layout         |
| Any other block | The provider's native form (when implemented), or a placeholder |

The mapping does not depend on how a block arrived.
A text file reaches the model in the same form whether the user attached it or a
tool returned it.
The position only determines which native forms the provider accepts; if a
provider does not support a block's native form in that position, the mapping
falls back to JP's text format.

Binary resources are a temporary exception.
Adapters already deliver some attached binary content natively: PDFs as
`document` blocks on Anthropic and as files on OpenAI, and binary files inline
on Google.
Those native forms stay in the user-message position (Phase 5).
In a tool result, a binary resource maps to a placeholder until native binary
tool-result support is added.

#### Text resources

| Adapter        | Provider wire format                                     |
| -------------- | -------------------------------------------------------- |
| Anthropic      | A `document` block, titled with the resource name or URI |
| Other adapters | The text layout                                          |

Anthropic accepts `document` blocks in both user messages and `tool_result`
content ([Anthropic tool results]).

The **text layout** is a line naming the resource by its name or URI, followed
by its text in a code fence:

````txt
src/main.rs
```
fn main() {}
```
````

The fence uses more backticks than any run of backticks inside the text, so
embedded code fences cannot close it.
[RFD 058] adds a language tag to the fence.

When attachments move onto the content mapping in Phase 5, adapters without a
native document form use the text layout instead of XML `<documents>` blocks.

A resource can carry `formatted` text supplied by the resource producer.
When present, the mapping delivers `formatted` text instead of the raw resource
text: as the body of the `document` block on Anthropic, and verbatim (without
the name line or code fence) on other adapters.

#### Other blocks

Follow-up RFDs add native mappings for other block kinds, starting with images
in [RFD 148].
[RFD 065] records user attachments as blocks on the user message, and Phase 5
routes them through the content mapping in the user-message position.

A response containing only text blocks maps to a plain string, keeping provider
requests for existing text-only conversations identical and preserving their
prompt caches.

### Review, edits, and delivery

The MCP Host's result modes operate on text:

| Case                                                              | Recorded content                                               |
| ----------------------------------------------------------------- | -------------------------------------------------------------- |
| Recorded unedited                                                 | The tool blocks                                                |
| Edited under `result = "edit"`                                    | The edited text as one text block, followed by non-text blocks |
| Written by the Host (denied, skipped, lost call, rejected result) | One text block                                                 |
| Truncated ([RFD 115])                                         | Text truncated from the end; non-text blocks preserved         |

The editor displays only the response text, omitting placeholders.
Size limits ([RFD 115]) measure text content.

The result delivered to the MCP caller always matches what is recorded.
An unedited response delivers the original tool blocks; when the Host modifies a
response, the delivered MCP result is rebuilt from the recorded blocks.

### Compaction

The compaction policies of [RFD 064] keep their semantics:

- Stripping a response replaces its content with a single text block containing
  the stripped status line.
- Omitting a tool call removes both the request and the response.
- An `over` size threshold compares the response text size plus the byte sizes
  of its binary payloads, read directly from blob reference metadata without
  loading the blobs.

### Fan-out

A fanned-out call ([RFD 117]) folds its operations into framed text using each
operation's text projection, so non-text blocks appear in their sections as
placeholders.

### Other readers

- **Command plugins** receive both forms through `read_events`.
  `serve-web` is updated to handle the array form alongside strings.
- **`jp_ffi`** loads responses through `jp_conversation` and displays the text
  projection.

## Drawbacks

- **`content` has two forms permanently.** Every reader of a serialized response
  must handle both a string and an array.
- **Older versions of `jp` cannot load conversations with non-text content or
  blob references.** Versions from before [RFD 144] report a type error on
  `content`, which does not explain that a newer `jp` wrote the file.
- **The type change is wide.** Every provider adapter moves to the content
  mapping, every reader of response text moves to `text()`, and most
  `ToolCallResponse` constructions live in tests.
- **Some MCP tools appear differently to the model.** A text resource previously
  sent as bare text arrives as a `document` block on Anthropic and as named,
  fenced text elsewhere.
  A binary resource previously sent as its URI becomes a placeholder, and
  images, audio clips, and resource links that were silently dropped become
  placeholder lines.
- **Editing loses structure.** After an edit, a text resource becomes plain text
  without its URI.
- **Attached text changes format on adapters without a document form.** It
  arrives as named, fenced text instead of an XML `<documents>` block.
- **`structured_content` is stored without a consumer yet.**

## Alternatives

### A narrower stored type

Defining a smaller enum covering only the block kinds JP handles was rejected in
[RFD 149].
It introduces a second vocabulary that would grow back toward `ContentBlock` as
more block kinds are supported.

### Keep the string and add a field for other blocks

Keeping `content` as a string and adding a second field for non-text blocks
would preserve compatibility with readers of the old shape.
Rejected because it loses the ordering between text and non-text blocks and
splits one result across two fields.

### Always write the array form

A single serialized form is simpler for readers of new data.
Rejected because readers must still accept the string form for existing
conversations.
Always writing arrays would also rewrite every stored response on first save,
break plugins that read `content` as a string, and make every conversation
unreadable to older versions of `jp` even when it contains only plain text.

### Convert existing conversations once

A migration command could rewrite every conversation into the array form so
readers could drop the string form.
Rejected because conversations live in places a single migration cannot reach:
other checkouts, other machines, and Git history.
Readers need the string form regardless.

### Record only the kinds JP acts on

Rejected because the recorded response would still differ from what was
delivered, contradicting the goal of [RFD 149] to preserve MCP's content model.

### The text layout on every provider

Using fenced text everywhere gives every model the same view of a resource.
Rejected for providers with a native document form, where text travels in a
structured request field so no delimiter can collide with the content, the name
travels as a title, and provider features built on native documents (such as
Anthropic citations) remain available.
[RFD 148] makes the same choice for images.

### Keep the XML form where there is no document form

Adapters without a native document form currently wrap attached text in an XML
`<documents>` block.
Rejected because it creates a third format for the same content alongside
`document` blocks and the fenced text returned by file tools, and because an XML
wrapper requires escaping its content or wrapping it in CDATA.

## Non-Goals

- **Native delivery of non-text content.** Each block kind has its own RFD; [RFD
  148] covers images.
- **Local tool output format.** [RFD 058] defines it.
  Until then, local commands return text.
- **Recording user attachments.** [RFD 065] records them as blocks on the user
  message using the same two forms of `content`.
  This RFD delivers them through the content mapping.
- **Language tags for fenced resources and deduplication.** [RFD 058] and [RFD
  067] define them.
- **Carrying non-text blocks through a fan-out fold.**

## Risks and Open Questions

- **Removing a block during review.** Under `result = "edit"`, the user edits
  text and cannot drop an image; rejecting the entire result is the only option.
  Whether the editor should allow removing individual blocks is open.
- **Placeholder wording.** Placeholders are computed rather than stored, so
  their wording can change, which alters requests for conversations containing
  those blocks.
- **`structured_content` has no size limit.** [RFD 115] measures text only.
  Whether to bound structured content is open.
- **Addresses into `content`.** Any code that addresses response `content` as a
  single string must also handle the array form.
- **Native form vs. one layout everywhere.** Neither model comprehension of
  `document` blocks vs. fenced text nor the behavior of long sessions with
  hundreds of `document` blocks has been measured.
  Because the format is computed per request and never stored, an adapter can
  switch formats at the cost of one prompt cache rebuild per conversation.
  The Anthropic adapter can move to the text layout if long sessions show worse
  results with `document` blocks.

## Implementation Plan

### Phase 1: The recorded type

Change `ToolCallResponse` to hold `Vec<ContentBlock>`, read and write both
stored forms, add `text()`, and migrate every reader to it.
The Host continues to record one text block, so every response is still written
in string form.

Before changing the type, add fixtures for existing stored responses (one
success and one failure) with tests verifying that they load, produce identical
provider payloads and terminal output, and serialize back byte-for-byte.

Depends on [RFD 149] Phase 2.
This phase can be merged independently.

### Phase 2: Payload fields

Register `ToolCallResponse` payload fields with the [RFD 066] payload visitor
and include binary payload sizes in compaction thresholds.

Depends on Phase 1 and [RFD 066] Phase 3.

### Phase 3: Record what tools return

Map tool results one to one in `executor::response()`, add placeholders to the
text projection, apply the review, edit, and truncation rules, and rebuild
delivered MCP results from recorded blocks.
Add the content mapping to each provider adapter: the `document` form in the
Anthropic adapter, the text layout in the others, and `formatted` text in both.
Update `async-anthropic` so tool result content accepts content blocks, as
required for `document` blocks in tool results.
Render non-text block placeholders in the terminal and in `jp conversation
print`.
Write the `response-blocks` feature ([RFD 144]) when a conversation first
records an array-form response.

Depends on Phase 2 so that payloads of recorded blocks pass through the blob
store from the first array-form response.

### Phase 4: Other readers

Update `serve-web` and `jp_ffi` to handle array-form responses.

Depends on Phase 1.

### Phase 5: Attached resources

Route chat request attachments through the content mapping in the user-message
position, replacing each adapter's separate attachment renderer and removing
`text_attachments_to_xml`.
This makes a one-time change to user messages in running conversations with
attached text on adapters without a native document form.

Preserve existing native binary attachment handling in the user-message
position, verified by a before-and-after request fixture with an attached PDF.

Depends on Phase 3 and [RFD 065] Phase 3.

## References

- [RFD 052]: Workspace sanitization.
- [RFD 058]: The tool output format.
- [RFD 064]: Compaction policies.
- [RFD 065]: User attachments as blocks of the user message.
- [RFD 066]: The blob store.
- [RFD 067]: Resource deduplication, which reads stored resource blocks.
- [RFD 094]: Audience filtering, which reads annotations on stored blocks.
- [RFD 109]: The JP MCP Server and the Host projection this RFD replaces.
- [RFD 110]: The Anthropic ACP flow.
- [RFD 115]: Bounded tool output.
- [RFD 117]: Tool call fan-out.
- [RFD 144]: Stored format compatibility and the `format` entry.
- [RFD 148]: Images in tool call responses.
- [RFD 149]: The shared content types.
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
