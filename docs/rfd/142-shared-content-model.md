# RFD 142: Shared Content Model

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Extends**: [RFD 109]
- **Required by**: [RFD 066], [RFD 143], [RFD 065]
- **Summary**: Defines one MCP-compatible set of content types in a `jp_content`
  crate for tools, the conversation stream, and attachments.

## Summary

This RFD defines one set of content types (`ContentBlock`, `Resource`, and their
parts) for everything JP holds as content: tool results, tool call responses in
the conversation stream, and attached resources.
The types move from `jp_tool` to a leaf crate, `jp_content`, follow MCP's
content model as a compatible superset, and no longer include questions.
Content sits in the message that brought it into the conversation, and a block
is handled the same way wherever it sits.

## Motivation

[RFD 109] shipped the content types in `jp_tool::content`, as the minimum its
service boundary needed.
[RFD 058], [RFD 065], and [RFD 066] were written before that, and each described
these types in its own way.
JP needs one definition that the code and those RFDs share.

Two more problems come from where the types live and what they include:

- **The conversation crate cannot use them.** [RFD 143] records content blocks
  in `ToolCallResponse` and [RFD 065] records resources in `ChatRequest`, both
  in `jp_conversation`.
  `jp_tool` is the SDK tool authors build against: it holds `Outcome`,
  `Context`, `Action`, the access policy, and tool definitions.
  A dependency from `jp_conversation` on it ties the stored conversation format
  to the tool protocol.
  `jp_attachment` has the same need, since handlers return `Resource` under [RFD
  065], and the same objection.
- **A question is not content.** `ContentBlock::Question` is a request the MCP
  Host resolves before a result exists.
  `to_mcp` in `jp_mcp::server::result` returns `ResultError::UnansweredQuestion`
  at run time for a variant the type allows, and a recorded response can never
  hold one.

## Design

### The rule: an MCP-compatible superset

Every content type is constructible from the fields MCP defines alone.
A field JP adds is optional and absent by default, so content from an MCP server
converts without synthesis and without loss.
A field MCP defines and JP does not act on is carried as data, not dropped.

JP data that has no field of its own goes in MCP's `_meta` under a
`computer.jp/` key, as `computer.jp/error` does today.

[RFD 065] introduced this rule for `Resource`.
It applies to every type below.

### The types

| Type                         | MCP counterpart    | JP additions                                |
| ---------------------------- | ------------------ | ------------------------------------------- |
| `ContentBlock::Text`         | `TextContent`      | `mime_type`                                 |
| `ContentBlock::Image`        | `ImageContent`     | none                                        |
| `ContentBlock::Audio`        | `AudioContent`     | none                                        |
| `ContentBlock::Resource`     | `EmbeddedResource` | `name`, `title`, `description`, `formatted` |
| `ContentBlock::ResourceLink` | `ResourceLink`     | none                                        |
| `Annotations`, `Role`        | the same           | none                                        |

These are the types in `jp_tool::content` today, without the `Question` variant.

`ToolResult`, `ToolStatus`, `ErrorDetails`, and `InputRequest` describe a tool
execution, not content, and stay in `jp_tool`.

### Where content sits

Content enters a conversation in a message: a user message or a tool call
response.
Each holds an ordered list of content blocks, and a block sits in the message
that brought it into the conversation.

| How content arrives               | It is a block of       |
| --------------------------------- | ---------------------- |
| The user writes it or attaches it | The user message       |
| A tool returns it                 | The tool call response |

A **resource** is a piece of content brought in from outside the conversation,
with a type of its own: a file, an image, a web page, the output of a command.
Three kinds of block hold one: a `resource` block, which names it by URI, and
the `image` and `audio` blocks, which carry no URI.
Text a tool writes as its answer is a `text` block and not a resource.
Attaching is one way a resource is brought in; what is recorded is the block.

JP has no content that belongs to a conversation as a whole.
A provider request is a list of messages, so content needs a position in one of
them, and a position that never changes keeps the start of the request, and the
provider's prompt cache, stable.

Everything that works on content works on blocks, and treats a block the same
way in either kind of message: delivery to a provider, compaction,
deduplication, and display.
A rule that holds for a resource the user attached holds for a resource a tool
returned.

### One serialized form

The types serialize to MCP's content block JSON:

```json
{
  "type": "resource",
  "resource": {
    "uri": "file:///project/src/main.rs",
    "mimeType": "text/x-rust",
    "text": "fn main() {}"
  }
}
```

JP additions serialize as optional fields and are omitted when absent.

One form serves every place content is written as JSON: the conversation stream,
the output a local tool writes, and the MCP wire.
On the MCP wire, `jp_mcp` keeps converting through `rmcp`'s model types, as it
does today.

### Binary payloads are bytes

The code holds binary content three ways:

- `ResourceContent::Blob(Vec<u8>)`, decoded bytes.
- `ResourceContent::EncodedBlob(String)`, base64 as an MCP server sent it.
- `ImageContent::data` and the audio block's `data`, base64 strings.

A binary payload is decoded bytes, in every type.
Base64 is how JSON carries bytes, so encoding and decoding happen where content
crosses into or out of JSON: at the MCP boundary and in serialization.
A payload that is not valid base64 fails the conversion at that boundary, the
way a malformed envelope does under [RFD 109].

Consumers that need the bytes (to hash them, to read an image header, to encode
them for a provider) get them without each decoding first, and identical bytes
have one representation.

### Questions are not content

`ContentBlock` has no `Question` variant.
A tool's output is an ordered sequence in which each item is content or a
question, and the type for that sequence lives in `jp_tool`:

```rust
// jp_tool
pub enum OutputItem {
    Content(ContentBlock),
    Question(InputRequest),
}
```

A tool can still place a question after the content that supports it.
The JP MCP Server resolves questions through the MCP Host before a result is
final, as it does today.
Everything that handles a result after that point (the MCP conversion, the
Host's recording, the stored response) takes `ContentBlock`, so "still requires
input" is no longer a state those functions can be handed.

### Built-in tools return output items

`BuiltinTool::execute` returns a tool's output, its output items and a status,
in place of `Outcome`.
A built-in tool is Rust code inside the JP process, so it needs no serialized
format to return a resource or an image.

`Outcome` converts into that output, as it converts into a `ToolResult` today,
so a built-in tool that returns `Outcome` keeps working.

### The crate

`jp_content` is a leaf crate that depends on `serde`, `serde_json`, and
`base64`.

| Crate             | Uses the types for                             |
| ----------------- | ---------------------------------------------- |
| `jp_tool`         | Tool results; re-exports them for tool authors |
| `jp_mcp`          | Conversion to and from the MCP wire            |
| `jp_conversation` | Content recorded in events                     |
| `jp_attachment`   | Resources returned by attachment handlers      |
| `jp_llm`          | Content mapped into provider requests          |

`jp_tool` re-exports the types, so a tool author's imports do not change.

### Compatibility

Nothing stored changes with this RFD.
The content types are not written to a conversation until [RFD 143] records
them, and the format a local tool writes stays as it is until [RFD 058].
Tool authors keep their imports through the `jp_tool` re-export, and the MCP
wire format is the one `rmcp` defines.
A built-in tool that returns `Outcome` keeps working through the conversion.

## Drawbacks

- **One more crate.** The workspace gains a crate for a few hundred lines of
  types.
- **Every match on `ContentBlock` changes.** Removing `Question` touches each
  site that matches on the enum, and the tool-side code moves to `OutputItem`.
- **Forwarded binary content is decoded and encoded again.** A result JP passes
  through unedited to an external MCP caller is decoded on receipt and encoded
  on delivery.
  The base64 text is equivalent but need not be byte-identical to what the
  server sent.

## Alternatives

### Keep the types in `jp_tool`

`jp_conversation` and `jp_attachment` would depend on `jp_tool`.
Rejected because the stored conversation format would then depend on the crate
that defines the tool protocol, and a change for tool authors could become a
change to the stored format.

### Put the types in `jp_conversation`

Rejected because `jp_tool` and `jp_mcp` would depend on the conversation crate.
[RFD 109] keeps `jp_mcp` free of `jp_conversation` so the JP MCP Server can be
reasoned about without it.

### A narrower type for stored responses

A stored tool call response could use its own small enum of the block kinds JP
acts on.
Rejected because it is a second vocabulary for the same content: converting to
it loses what the rule above says to carry, and every RFD that needs more of a
stored block (annotations in [RFD 094], resources in [RFD 067]) grows it back
toward `ContentBlock`.

### A stream event for each resource

A resource could be an event of its own, placed alongside the message it arrived
with, for the user and for tools alike.
Rejected for four reasons:

- A tool result already holds resources in order among its other blocks, so the
  event would be a third place for a resource, not the only one.
- A compaction of a turn's tool calls would not reach a resource a tool call
  produced.
- Content from outside the conversation is untrusted.
  Anthropic asks for it to stay inside tool results, not in plain user content
  ([Anthropic tool results]), and an event of its own would be delivered as user
  content.
- Every provider adapter would need placement rules for an event that is neither
  a message nor a response.

### Keep `Question` as a variant

Rejected because every function that takes final content then has to handle or
reject a variant it can never legitimately receive.

## Non-Goals

- **The format local tools write.** [RFD 058] defines it.
- **Recording content in the conversation stream.** This RFD makes the types
  available to `jp_conversation`; what an event holds is decided separately.
- **The attachment model.** [RFD 065] defines how handlers produce resources and
  when a declared attachment is resolved.
- **Storing payloads outside `events.json`.** [RFD 066] defines it.

## Risks and Open Questions

- **Two definitions of one wire shape.** `rmcp`'s model types are
  `#[non_exhaustive]`, so `jp_mcp` converts through the serialized form.
  The JP types and `rmcp`'s can drift apart; the conversion tests in
  `jp_mcp::server::result` are what catches it.
- **Invalid base64 fails the call.** A server that sends undecodable image data
  gets its whole result rejected.
  That matches how [RFD 109] treats malformed envelopes, and it is stricter than
  carrying the string through.
- **The name `OutputItem`.** It has to read well alongside `ToolResult` and
  `ContentBlock`; the implementation may find a better one.

## Implementation Plan

### Phase 1: The crate

Create `jp_content`, and move into it the content types that do not depend on
`jp_tool`: `Resource`, `ResourceContent`, `ImageContent`, `ResourceLink`,
`Annotations`, `Role`, and the types those are built from.
Re-export them from `jp_tool`.
`ContentBlock` stays in `jp_tool` for this phase: its `Question` variant holds
`InputRequest`, which is built from `jp_tool`'s `QuestionId` and `AnswerType`,
and a leaf crate cannot depend on the crate that re-exports it.

Give `Resource` the serialized form of a `resource` block (see [One serialized
form](#one-serialized-form)).
It has none today, and [RFD 065] stores a resource in that form before any phase
here writes a `ContentBlock`.

No behavior changes.
This phase can be merged independently.

### Phase 2: Questions out of `ContentBlock`

Remove `ContentBlock::Question`, add the output item type to `jp_tool`, and move
`ContentBlock` to `jp_content`.
Change the functions that handle final results to take `ContentBlock`.
`ResultError::UnansweredQuestion` and the check behind it are removed.
Change `BuiltinTool::execute` to return output items, with `Outcome` converting
into them.
Depends on Phase 1.

### Phase 3: Binary payloads as bytes

Hold binary payloads as decoded bytes, remove `ResourceContent::EncodedBlob`,
and decode at the MCP boundary.
Depends on Phase 1.

## References

- [RFD 058]: The tool output format, which serializes these types.
- [RFD 065]: The attachment model, which uses `Resource` and introduced the
  superset rule.
- [RFD 066]: The blob store, which holds large payloads.
- [RFD 067]: Resource deduplication, which reads stored resource blocks.
- [RFD 094]: Audience filtering, which reads annotations on stored blocks.
- [RFD 109]: The JP MCP Server, which shipped the types in `jp_tool::content`.
- [MCP content blocks]: `TextContent`, `ImageContent`, `AudioContent`,
  `ResourceLink`, and `EmbeddedResource`.
- [Anthropic tool results]: untrusted content belongs inside tool results.

[Anthropic tool results]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls
[MCP content blocks]: https://modelcontextprotocol.io/specification/2025-11-25/server/tools#tool-result
[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 067]: 067-resource-deduplication-for-token-efficiency.md
[RFD 094]: 094-built-in-tell_user-tool-for-mid-turn-user-addressed-messages.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
