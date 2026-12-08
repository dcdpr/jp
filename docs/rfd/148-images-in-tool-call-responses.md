# RFD 148: Images in Tool Call Responses

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Requires**: [RFD 143]
- **Required by**: [RFD 145]
- **Summary**: Delivers images in tool call responses to models that accept
  them, with one validation and provider mapping shared with attachments.

## Summary

This RFD delivers the images a tool returns to the model.
JP checks each image when it is recorded, and a provider adapter sends it in the
provider's native form when the model accepts images.
An image that cannot be delivered reaches the model as a placeholder that gives
the reason.
The same checks and the same mapping apply to images the user attaches.

## Motivation

A tool can produce an image, and the model never sees it.

Browser automation is where this hurts.
During web development the assistant edits a stylesheet, asks a browser MCP
server for a screenshot, and cannot look at the result.
The user attaches the file by hand with `jp query -a <path>` on the next turn.
The workspace's own `debug_app_screenshot` tool states the limit in its summary:
"The image reaches the assistant only when a human attaches the file on a
following turn."

An image reaches a tool call response in two ways.
An MCP tool returns it as an `image` block, or the assistant attaches a file
another tool saved, such as a screenshot, with the `add_attachment` tool of [RFD
145].
[RFD 143] records both in the conversation, and its content mapping delivers an
image as a placeholder.
The model reads `[image: image/png, 1.2 MB]`; the pixels are stored and not
sent.

JP already sends images to providers on a second path, attachments, and that
path has rules of its own:

- Seven provider adapters each map a binary attachment to a native image part.
- The file handler caps a binary file at 10 MiB (`MAX_BINARY_SIZE`).
- An attachment the provider cannot take is skipped with a log line; the
  Anthropic adapter does this for an unsupported media type, and the model is
  not told.

Provider limits do not distinguish the two paths.
Anthropic counts every image in a request, attached or returned by a tool,
toward one limit.
Two sets of rules for one kind of content cannot enforce it.

## Design

### What the user sees

A tool that returns an image needs no `-a` flag and no extra turn: the assistant
receives the image with the tool result.

In the terminal and in `jp conversation print`, the tool result shows one line
per image:

```txt
[image: image/png, 2880x1800, 1.2 MB]
```

When `style.results_file_link` is enabled for the tool, JP writes the image to a
file and links it, so the user can open what the assistant saw.

### Image content

**Image content** is a `ContentBlock::Image`, or a `Resource` whose content is
bytes and whose MIME type is an image type ([RFD 149]).
This RFD treats both the same way, in whichever event holds them: a
`ToolCallResponse`, and a `ChatRequest` once [RFD 065] records attachments
there.

### Checks when an image is recorded

The MCP Host checks each image in a tool result before it records the response:

1. The image header identifies a PNG, JPEG, GIF, or WebP file and gives its
   pixel dimensions.
2. The image is at most 5 MB (`MAX_IMAGE_BYTES`).

An image that passes is recorded with the detected format as its MIME type, and
with its dimensions in `_meta`:

```json
{
  "type": "image",
  "mimeType": "image/png",
  "data": "...",
  "_meta": {
    "computer.jp/image": {
      "width": 2880,
      "height": 1800
    }
  }
}
```

Display, placeholders, and provider limits read the dimensions from there and
never need the bytes.

A tool result that holds an image failing either check is a failed tool call.
The Host writes the response ([RFD 143]): an error that names the check, and
none of the tool's blocks.

```txt
The tool ran, and JP rejected its result: an image of 6.2 MB exceeds the 5.0 MB image limit.
```

The assistant reads the error and can ask for a smaller capture or another
format.
The error says that the tool ran, so that the assistant does not repeat an
action for its side effects.

JP does not resize or re-encode an image.
Reading the dimensions needs the header only; the `imagesize` crate reads it
without decoding the image, so JP takes no image decoding dependency.

An attached image goes through the format check when it is resolved.
A file named directly that fails it is an error: the command stops before a
request is sent, and `add_attachment` ([RFD 145]) returns the error to the
assistant.
A file that a directory or a glob pattern matched is kept as a binary resource
that is not image content, and the model reads the placeholder [RFD 143] gives
such a resource.
An attached image's size is bounded by the file handler's 10 MiB cap and by the
provider's limit, not by `MAX_IMAGE_BYTES`: that constant bounds what a tool
adds to a conversation unasked.

### The decision per request

For each piece of image content in the Compacted View, the provider adapter
delivers the image in native form when all of these hold:

- The model accepts image input.
- The provider accepts an image in that position.
- The image is within the provider's limits.

Otherwise the adapter writes a placeholder in the image's position.

| Provider                                      | Image in a tool result                                   |
| --------------------------------------------- | -------------------------------------------------------- |
| Anthropic                                     | `image` blocks in the `tool_result` content list         |
| OpenAI                                        | `input_image` items in the `function_call_output` array  |
| Google                                        | Image parts in the function response, Gemini 3 and later |
| OpenRouter, Ollama, llama.cpp, vLLM, Cerebras | Placeholder                                              |

The decision is made per request from recorded content.
Switching models mid-conversation never invalidates the history: the same stream
delivers pixels to one model and placeholders to another.

This RFD adds the image case to the content mapping of [RFD 143]: each adapter
maps image content to the provider's image part.
The mapping serves both positions, so an image the user attaches follows the
same rules, and an attachment the provider cannot take becomes a placeholder the
model can read.

### Model capability

`ModelDetails` gains `image_input: Option<bool>`, alongside `structured_output`.
Provider model tables set it.
`None` means unknown, and an adapter delivers images only for `Some(true)`.

### Provider limits

A limit that makes a provider reject the request is enforced in the adapter, as
a function of the request being built.
For Anthropic:

| Limit                                                           | Effect                                                    |
| --------------------------------------------------------------- | --------------------------------------------------------- |
| An image has a side over 8000 px                                | That image becomes a placeholder                          |
| An image is over 10 MB once base64-encoded                      | That image becomes a placeholder                          |
| The request holds more than 20 images                           | Each image with a side over 3000 px becomes a placeholder |
| The request holds more images than the model allows per request | The oldest images become placeholders                     |
| The serialized request is over the request size limit           | The oldest images become placeholders, until it fits      |

The count and the request size include attached images.

The request size limit is 128 MB on the Claude API, and it counts the whole
request.
Images can reach it before they reach a count: thirty images of 4 MB each, none
with a side over 3000 px, pass every other row of the table, and their base64
alone is 160 MB.

These rules keep a request valid.
They do not decide how many images a conversation should carry; that is a
compaction decision and outside this RFD.

### Placeholders

A placeholder for an image the model does not receive names the image and the
reason:

```txt
[image omitted: image/png, 2880x1800, 1.2 MB; this model does not accept images]
```

The reasons are:

- `this model does not accept images`
- `this provider does not accept images in tool results`
- `exceeds the provider's dimension limit`
- `exceeds the provider's size limit`
- `exceeds the provider's image count for one request`
- `exceeds the provider's request size`

A placeholder is computed for the request being built and is never stored ([RFD
143]).

### The Anthropic ACP flow

The ACP flow ([RFD 110]) builds its history with the Anthropic request builder.
It delivers placeholders for recorded images until a qualification run covers
image blocks in replayed tool results.
The live call is unaffected: the agent receives the MCP result from the JP MCP
Server directly.

### Compatibility

This RFD adds no stored form of its own.
It writes one optional key, `computer.jp/image`, into the `_meta` of an image
block that [RFD 143] already stores.

An image recorded without that key stays valid, whether it was recorded before
these checks existed or written by hand.
JP shows it without dimensions and reads its header when a request first needs
its bytes.
If the header check fails then, the image is a placeholder for that request and
the stored block is left as it is.

## Drawbacks

- **Nothing bounds the images in a conversation.** Every delivered image is sent
  again with each later request until a compaction removes it.
  Anthropic counts up to 4,784 tokens for one image on its high-resolution
  models.
- **Oversized images are lost.** JP does not resize.
  A capture over the record limit fails its tool call, one over a provider limit
  reaches the model as a placeholder, and either has to be taken again.
- **A failed check fails the whole result.** Text returned by the tool alongside
  the image is not recorded, and the tool's side effects have happened.
- **The 21st image can break the prompt cache.** When a request first holds more
  than 20 images, earlier images over 3000 px turn into placeholders, which
  changes the request from the first of them onward.
- **Two size limits.** A tool-returned image is capped at 5 MB and an attached
  file at 10 MiB.
- **Three providers.** Models behind the other adapters read placeholders.

## Alternatives

### Describe the image in text

A tool runs a vision query on the file and returns a description.
The assistant never sees the pixels it is asked to judge.
It works as a stopgap, not as the design.

### A separate mapping for tool responses

Tool response images could get their own checks and mapping, leaving attachments
as they are.
Rejected because provider limits count both, and the two mappings would disagree
on what an unsupported image becomes.

### Put text where a failed image was

An earlier version of this RFD kept the rest of a tool result and recorded a
line of text in place of an image that failed a check.
Rejected because the call then reads as a success with a stand-in inside it,
which is easy to miss, and because that line would be stored where every other
placeholder is computed ([RFD 143]).
A result that fails conversion is already a failed call ([RFD 149]).

### A window applied when the request is built

An earlier version of this RFD delivered only the most recent ten images and
turned older ones into placeholders while projecting the stream.
Rejected because the Compacted View would then depend on constants in the
running build instead of on what the stream records: a later build with another
window would project an old conversation differently.
[RFD 064] records such decisions as compaction events, and image retention
belongs there.

### Deliver images in a following user message

A provider without images in tool results could receive the image in a user
message placed after the tool results.
Deferred: role ordering rules differ per provider and per chat template, and no
current workflow needs images on those providers.

### Resize in JP

Downscaling an oversized capture keeps it visible.
Rejected because it needs an image decoding and encoding dependency for a case
the assistant can fix by asking for a smaller capture.

## Non-Goals

- **Deciding how many images a conversation keeps.** Compaction owns it.
- **Images from local and built-in tools.** Both return text until [RFD 058]
  gives them a format with `image` blocks; those images then arrive here like
  any other.
- **Turning a file path into an image.** A tool that writes a screenshot to disk
  returns a path.
  The assistant attaches such a file with the `add_attachment` tool of [RFD
  145], and this RFD delivers it as an image.
- **Audio and documents in tool results.** They stay placeholders.
- **Inline images in the terminal.** The terminal shows a line and a file link.
- **Images from fanned-out calls.** A fanned-out call folds its operations into
  text ([RFD 143]).
- **Configuration.** The limits are constants until a second workflow needs
  different values.

## Risks and Open Questions

- **The motivating tool saves a file.** As this project uses Safari's
  `screenshot` tool, the caller names a path and the tool saves the PNG there.
  Apple documents it only as one that "captures a screenshot of the current page
  as a PNG" ([Safari MCP server]).
  The web development case needs [RFD 145] as well as this RFD.
- **The 5 MB limit** is a starting value.
- **No per-cycle budget for image bytes.** A tool that returns many images under
  the limit in one response is recorded in full.
  A batch budget like the ceiling in [RFD 115] covers it if such tools appear.
- **Model data.** Anthropic documents vision on every model.
  The OpenAI and Google tables need the field filled in, and [RFD 125]'s
  per-provider `models` table is where a user would correct it.
- **Forked provider crates.** The OpenAI and Google request types come from
  forks of `openai_responses` and `gemini_client_rs`.
  Native delivery there needs changes to those forks.
- **Secondary requests.** Title generation, turn summaries, and inquiries build
  requests from the same stream.
  Whether they receive pixels or placeholders is open; placeholders are the
  cheaper default.
- **Image link files.** [RFD 137] defines link files as plain text.
  An image link file holds the image under its own extension, which that RFD has
  to allow.
- **Untrusted bytes.** JP reads image headers and never decodes pixels.
  The linked file is opened by the user's own viewer.

## Implementation Plan

### Phase 1: Checks and display

Check images when the Host records a response, fail a call whose image does not
pass, store dimensions under `computer.jp/image`, and show images in the
terminal and in `jp conversation print`.
The model reads a placeholder with dimensions.

Depends on [RFD 143] Phase 3.

### Phase 2: The decision and model capability

Add `ModelDetails::image_input`, the shared decision, and the placeholder
reasons.
Every adapter still sends placeholders.

Depends on Phase 1.

### Phase 3: Anthropic delivery

Map image content in the Anthropic adapter and enforce its limits.
Test a request that reaches the request size limit before it reaches an image
count.
The ACP flow keeps placeholders.

Depends on Phase 2.

### Phase 4: OpenAI and Google delivery

Map image content in each adapter.
The two can be merged independently of each other.

Depends on Phase 2.

### Phase 5: Attachments through the same mapping

Check attached images when they are resolved, and replace each adapter's
attachment image mapping with the shared one.

Depends on Phase 3 for Anthropic and Phase 4 for the others.

### Phase 6: Other readers

Show images in the `serve-web` plugin, which reads the bytes through the blob
store ([RFD 066]).

Depends on Phase 1.

## References

- [RFD 058]: The tool output format, which lets local and built-in tools return
  images.
- [RFD 064]: Compaction, which decides what a conversation keeps.
- [RFD 065]: Attachments as resources.
- [RFD 066]: The blob store, which holds image bytes.
- [RFD 110]: The Anthropic ACP flow.
- [RFD 115]: Bounded tool output for text.
- [RFD 125]: Configured model details.
- [RFD 137]: Link files.
- [RFD 149]: The content types.
- [RFD 143]: Content blocks in the conversation stream.
- [RFD 145]: The `add_attachment` tool, with which the assistant attaches a
  saved file.
- [Anthropic vision limits]: image count, size, dimension, and token rules.
- [Anthropic tool results]: `tool_result` content as a list of blocks.
- [OpenAI function calling]: image items in a function call output.
- [Gemini function calling]: multimodal function responses.
- [Safari MCP server]: the tools Safari's MCP server provides.

[Anthropic tool results]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls
[Anthropic vision limits]: https://platform.claude.com/docs/en/build-with-claude/vision
[Gemini function calling]: https://ai.google.dev/gemini-api/docs/function-calling#multimodal
[OpenAI function calling]: https://developers.openai.com/api/docs/guides/function-calling
[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 110]: 110-anthropic-subscription-queries-via-acp.md
[RFD 115]: 115-bounded-tool-output.md
[RFD 125]: 125-configured-model-details-per-provider.md
[RFD 137]: 137-stable-storage-for-link-files.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 145]: 145-built-in-add_attachment-tool.md
[RFD 149]: 149-shared-content-model.md
[Safari MCP server]: https://developer.apple.com/documentation/safari-developer-tools/connecting-an-ai-agent-to-safari
