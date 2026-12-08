# RFD 058: Typed Content Blocks for Tool Responses

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-03-15
- **Required by**: [RFD 067]
- **Extended by**: [RFD 094]
- **Requires**: [RFD 143]
- **Summary**: Replaces opaque tool output strings with typed `text`, `image`,
  `resource`, and `question` content blocks aligned with MCP's `CallToolResult`.

## Summary

This RFD gives local tools an output format of typed content blocks (`text`,
`image`, `resource`, and `question`) aligned with MCP's `CallToolResult` model,
plus a stateful response envelope for long-running tools.
The `Outcome` envelope it replaces stays readable during a transition.
Returning structured blocks instead of opaque strings gives JP the resource URIs
and metadata needed for consistent formatting and cross-turn deduplication.

## Motivation

`jp_tool::Outcome::Success { content: String }` represents all tool output as an
opaque string, so JP cannot distinguish between the contents of `main.rs` and a
status message like `"check succeeded, no warnings."` As a result, JP cannot:

- **Control resource formatting.** Each tool invents its own presentation,
  wrapping content in Markdown fences, XML, or plain text.
  JP cannot enforce consistent formatting or adapt it per model or
  configuration.

- **Reason about resource identity.** Without URIs, JP cannot tell when two tool
  calls return the same file, or when a tool returns a file already provided as
  an attachment.
  This blocks resource-level optimizations such as deduplication.

MCP tools return typed content blocks with URIs, `mimeType`s, and annotations,
and JP carries them through the JP MCP Server intact ([RFD 109]).
Local commands and built-in tools cannot produce them: both speak `Outcome`,
which carries text, an error, or a question.
Replacing `Outcome` with typed content blocks lets tools return structured
output with optional identity metadata (URIs and `mimeType`s), and lets JP
process local, MCP, and builtin tool responses through a single typed pipeline.

### Why MCP's content model?

MCP's `CallToolResult` already defines `text` and `resource` content blocks
identified by URIs and `mimeType`s.
Designing a custom schema would produce something nearly identical.
Adopting MCP's schema:

- Avoids duplicating existing types.
- Lets MCP tool responses pass through without lossy conversion.
- Grounds the content model in a stable, externally maintained specification.

Local tools do not become MCP servers.
They remain one-shot processes that write JSON to stdout; only the content
schema is shared with MCP, not the transport.

JP also supports **unstructured text output** as a first-class path.
A local tool can be a shell script or a direct call to `fd`: any stdout that is
not valid JSON is delivered to the LLM as-is.
Because unstructured output carries no metadata, it cannot participate in
resource-level features such as deduplication or JP-controlled formatting.

## Design

> [!TIP]
> [RFD 142] defines the content types this format serializes and the
> MCP-compatible superset rule that governs them.
> [RFD 143] records the blocks a tool returns in the conversation.
> This RFD defines the format local and built-in tools write.

### Response format

A tool's stdout is a JSON object with a `content` array of typed content blocks:

```json
{
  "content": [
    {
      "type": "text",
      "text": "Check succeeded."
    }
  ]
}
```

If stdout is not valid JSON, or is JSON in neither this format nor the `Outcome`
envelope it replaces (see [Compatibility with the `Outcome`
envelope](#compatibility-with-the-outcome-envelope)), JP treats the entire
output as a single `text` block.
This raw-text fallback is a permanent, supported path, not a deprecated
compatibility mode.

### Content block types

#### `text`

A `text` block carries informative text that the tool formats itself and JP
passes to the LLM as-is:

```json
{
  "type": "text",
  "text": "Check succeeded. No warnings or errors found."
}
```

Text blocks may carry an optional `mimeType` describing the format of the text:

```json
{
  "type": "text",
  "text": "## Summary\n\nAll checks passed.",
  "mimeType": "text/markdown"
}
```

`mimeType` on `text` is a JP extension following the MCP-compatible superset
rule of [RFD 142] (MCP's `TextContent` has no `mimeType`).
MCP tools never set it, and omitting it means plain text.
The field is defined for future JP-side presentation; JP does not act on it
initially, and LLM delivery always passes the text through unchanged.

Matching MCP's `TextContent` schema, `text` blocks also accept standard MCP
annotations (`audience`, `priority`, `lastModified`):

```json
{
  "type": "text",
  "text": "Summary for the user.",
  "annotations": {
    "audience": [
      "user"
    ]
  }
}
```

JP defines the annotation types for MCP compatibility but does not act on them
initially.

#### `resource`

A `resource` block carries content identified by a URI and `mimeType`.
JP owns its formatting and can apply resource-level optimizations:

```json
{
  "type": "resource",
  "resource": {
    "uri": "file:///project/src/main.rs",
    "mimeType": "text/rust",
    "text": "fn main() {}"
  }
}
```

Resource blocks carry content inline, as either text or binary (base64 `blob`):

```json
{
  "type": "resource",
  "resource": {
    "uri": "file:///project/logo.png",
    "mimeType": "image/png",
    "blob": "<base64-encoded data>"
  }
}
```

The `uri` field identifies the resource using standard URI schemes:

- `file:///path` for files (canonicalized by JP relative to the workspace root)
- `https://...` for web resources
- Custom schemes for other resource types

The `mimeType` field tells JP how to format the content.
For `text/rust`, JP wraps the content in a ` ```rs ` fenced code block.
If `mimeType` is unknown or absent, JP falls back to a plain code fence with no
language tag.

MCP servers may also return `resource_link` blocks (a URI without inline
content), which JP resolves through the MCP client's `resources/read`
capability.
Local tools must embed content inline as a `resource` block instead: one-shot
tools exit after responding and cannot serve follow-up fetches, and this RFD
does not define a fetch mechanism for stateful local tools.

Resource blocks also accept MCP's optional annotations (`audience`, `priority`,
`lastModified`) and the optional JP extension fields (`name`, `title`,
`description`) defined in [RFD 142].
Extension fields are `Option<T>` on the internal `Resource` type and default to
`None` when omitted (such as in MCP tool responses).

##### Tool-provided formatting

When a tool needs custom presentation instead of JP's default `mimeType`-based
formatting, it can provide a `formatted` field alongside the raw content:

````json
{
  "type": "resource",
  "resource": {
    "uri": "file:///project/src/main.rs",
    "mimeType": "text/rust",
    "text": "fn main() {\n    println!(\"Hello world!\");\n}"
  },
  "formatted": "```rs (src/main.rs, lines 1-3)\nfn main() {\n    println!(\"Hello world!\");\n}\n```"
}
````

JP delivers `formatted` to the LLM verbatim while still using `resource.text` or
`resource.blob` for checksums and identity matching.
Separating presentation from identity lets tools supply custom formatting
without opting out of deduplication.

#### `image`

An `image` block carries an image for the model to inspect, such as a screenshot
or a rendered chart.
It matches MCP's `ImageContent`: base64 `data` and a `mimeType`.

```json
{
  "content": [
    {
      "type": "text",
      "text": "Captured the frontmost window."
    },
    {
      "type": "image",
      "data": "<base64-encoded data>",
      "mimeType": "image/png"
    }
  ]
}
```

JP checks, records, and delivers the image as [RFD 141] defines, whichever kind
of tool returned it.
An image that passes the record-time checks is recorded with the rest of the
result.
One that fails them fails the whole call: JP records an error that names the
check and none of the tool's blocks, so text the tool returned with the image is
not recorded either.
A placeholder is for a recorded image that a later request cannot deliver, and
it gives the reason.
The limits of [RFD 141] apply unchanged, so a tool keeps a capture within them,
for example by capturing one window instead of the whole screen.

A tool embeds the image bytes in the block.
Like `resource` content, an image cannot be passed by path: a one-shot tool has
exited by the time JP could read the file, and a file on disk can change after
the response is recorded.

`image` blocks accept the MCP annotations that `text` blocks accept.

An image can also be carried in a `resource` block whose `blob` has an image
`mimeType`.
[RFD 141] delivers both to the model the same way.
Use `image` for an image without a persistent URI, such as a screenshot, and
`resource` for a file or entity that has a URI.

#### `question`

A `question` block requests input from the user or assistant.
Because questions are content blocks rather than a separate response type, a
tool can return them alongside other content:

```json
{
  "content": [
    {
      "type": "resource",
      "resource": {
        "uri": "file:///project/src/main.rs",
        "mimeType": "text/rust",
        "text": "fn main() {}"
      }
    },
    {
      "type": "resource",
      "resource": {
        "uri": "file:///project/src/lib.rs",
        "mimeType": "text/rust",
        "text": "pub mod config;"
      }
    },
    {
      "type": "question",
      "question": {
        "id": "confirm",
        "text": "Apply these changes to a third file?",
        "schema": {
          "type": "boolean"
        },
        "default": true
      }
    }
  ]
}
```

Here, the two `resource` blocks provide context while the user or LLM decides
how to answer.
Content blocks preceding a question appear above the terminal prompt for
user-targeted inquiries, or in the assistant request for LLM-targeted inquiries.
The question's `text` field is a one-line prompt label shown next to the input
field; supporting material (diffs, file contents, explanations) belongs in
accompanying `text` or `resource` blocks.

JP presents the question, collects the answer, and re-executes the tool with the
accumulated answers.
JP does not stitch content across invocations: each response is the complete
output for that invocation, and content blocks returned alongside a question
serve only as context during the inquiry.
On re-execution, a one-shot tool returns its full output (for example, all four
`resource` blocks), which becomes the tool call result; a stateful tool returns
the response for the current `fetch` or `apply` call.

##### Question schema

Questions use JSON Schema to define the expected answer:

```json
{
  "type": "question",
  "question": {
    "id": "target_branch",
    "text": "Which branch should I merge into?",
    "schema": {
      "type": "string",
      "enum": [
        "main",
        "develop",
        "staging"
      ]
    },
    "default": "main"
  }
}
```

A response may contain multiple questions.
JP displays all blocks in array order: content blocks before a question provide
context for that question, and content blocks after the final question render
normally.

JP maps common schema patterns to terminal prompts:

| Schema                                | Terminal prompt |
| ------------------------------------- | --------------- |
| `{ "type": "boolean" }`               | Yes/No prompt   |
| `{ "type": "string", "enum": [...] }` | Select prompt   |
| `{ "type": "string" }`                | Text input      |

For complex schemas (nested objects, arrays) that do not map to a simple prompt,
JP opens the user's editor with a JSON template matching the schema.
LLM-targeted inquiries work with any schema, since JP sends the schema directly
to the model.

`jp_tool` provides an `AnswerType` convenience enum (`Boolean`, `Select`,
`Text`) that generates the corresponding JSON Schema.
Tool authors can use either `AnswerType` or raw JSON Schema.

##### Relationship with MCP elicitation

MCP's elicitation system (`elicitation/create`) serves the same purpose: the
server asks the client for input using a JSON Schema form.
JP normalizes MCP elicitation requests and local tool `question` blocks (whether
built from `AnswerType` or raw JSON Schema) into a single internal
`InputRequest` type.

While MCP elicitation targets only the user, JP also supports assistant-targeted
inquiries that route questions to the LLM.
Target selection comes from JP's tool configuration, not from the tool output.

### Error responses

Following MCP's convention, a tool reports an error by setting `isError: true`
in its JSON output and placing the error message in `content`:

```json
{
  "content": [
    {
      "type": "text",
      "text": "File not found: foo.rs"
    }
  ],
  "isError": true
}
```

JP extends this with optional metadata via MCP's `_meta` field:

```json
{
  "content": [
    {
      "type": "text",
      "text": "File not found: foo.rs"
    }
  ],
  "isError": true,
  "_meta": {
    "computer.jp/error": {
      "transient": true,
      "trace": [
        "io error: No such file or directory (os error 2)"
      ]
    }
  }
}
```

- `transient`: Whether the error is retryable.
- `trace`: Error source chain for debugging.

When `_meta."computer.jp/error"` is absent, errors are treated as non-transient
with no trace.

### Stateful tool responses

The content block format also supports long-running tools that persist across
multiple interactions (e.g., interactive git staging, persistent shell
sessions).
A stateful tool response includes a `computer.jp/status` field in `_meta`:

```json
{
  "content": [
    {
      "type": "text",
      "text": "Stage this hunk? [y/n/...]"
    }
  ],
  "_meta": {
    "computer.jp/status": "running"
  }
}
```

The `computer.jp/status` field uses the following states (see [RFD 009]):

| Status    | Meaning                                 |
| --------- | --------------------------------------- |
| `running` | Tool is active, may have partial output |
| `waiting` | Tool needs input (content includes      |
|           | `question` blocks)                      |
| `stopped` | Tool has finished (content is the final |
|           | result)                                 |

When `computer.jp/status` is omitted, the status defaults to `stopped`
(completed in a single invocation), so one-shot tools never need to set it.
The stateful envelope is opt-in for tools that declare stateful support.

A `waiting` response combines content and questions naturally:

```json
{
  "content": [
    {
      "type": "text",
      "text": "Diff for hunk 3/5:"
    },
    {
      "type": "text",
      "text": "@@ -10,3 +10,4 @@\n+    new_line();"
    },
    {
      "type": "question",
      "question": {
        "id": "hunk_3",
        "text": "Stage this hunk?",
        "schema": {
          "type": "string",
          "enum": [
            "y",
            "n",
            "s",
            "q"
          ]
        },
        "default": "y"
      }
    }
  ],
  "_meta": {
    "computer.jp/status": "waiting"
  }
}
```

Each stateful interaction produces its own `ToolCallResponse` for the LLM.
The tool process manages its own state while JP relays responses without
stitching them together.
When the tool returns `stopped`, that response's content blocks are the final
result (or the final error if `isError: true`).

This RFD defines only the response content format; [RFD 009] defines the
stateful execution model (handle registry, `spawn`/`fetch`/`apply`/`abort`
actions, and one-shot wrapping).

### Internal representation

A tool's output parses into the content types of [RFD 142], which serialize to
the block format above.
A `question` block is not content: it parses into an `InputRequest`, and a
tool's output is a sequence of items that are each content or a question.

```rust
// jp_tool
pub enum OutputItem {
    Content(ContentBlock),
    Question(InputRequest),
}

/// A request for input from the user or assistant.
pub struct InputRequest {
    /// Unique ID for correlating answers on re-execution.
    pub id: String,
    /// Short prompt label (one-liner).
    /// Displayed alongside the input field in the terminal, or as the question
    /// text sent to the assistant.
    /// Supporting context belongs in content blocks, not here.
    pub text: String,
    /// JSON Schema defining the expected answer shape.
    pub schema: serde_json::Map,
    /// Default value, if any.
    pub default: Option<serde_json::Value>,
}
```

Local commands, built-in tools, and MCP tools all produce this sequence.
Built-in tools return it directly ([RFD 142]); this RFD defines the JSON format
that local commands write to stdout.

### Recording blocks in the conversation

[RFD 143] records the content a tool returns in `ToolCallResponse`, block by
block, and owns the stored format.
Nothing in this RFD changes what is recorded: once a local or built-in tool
returns a `resource` or `image` block, the conversation holds it as it holds one
from an MCP tool.
`question` blocks are never recorded; the inquiry flow resolves them before a
response exists.

### Response parsing

`parse_command_output` in `jp_mcp::server` is the single entry point for parsing
local tool stdout.
It tries three forms in order:

1. A JSON object with a `content` array is the block format: typed content
   blocks, `question` blocks, and any `_meta."computer.jp/status"` field.
2. An `Outcome` envelope is read as it is today.
3. Anything else is raw text, wrapped in a single `text` block.

### Compatibility with the `Outcome` envelope

Tools written before this RFD print an `Outcome` envelope:

```json
{
  "type": "success",
  "content": "Check succeeded."
}
```

Three kinds of tool depend on it:

| Tool                                         | Depends on                              |
| -------------------------------------------- | --------------------------------------- |
| A local command, in any language             | The envelope on stdout                  |
| A Rust tool built on `jp_tool`               | The `Outcome` type                      |
| A JP-aware upstream MCP tool ([RFD 111]) | The envelope inside a single text block |

None of them has to change when the block format arrives:

- **Both forms are read.** An envelope converts to the output a block-format
  response produces: `success` becomes one `text` block, `error` becomes a
  failed result with its `transient` flag and trace, and `needs_input` becomes a
  question.
  The two forms cannot be mistaken for each other: an envelope has a top-level
  `type` and a string `content`, and the block format has no top-level `type`
  and an array `content`.
- **Tools move one at a time.** `jp_tool::Outcome` stays, marked deprecated, and
  converts into output items.
  A tool in `.config/jp/tools` moves to content blocks when it has something to
  return that an envelope cannot carry.
- **A deprecated envelope is reported.** The first time a local tool's output is
  read as an envelope in a run, JP logs a warning that names the tool.
- **Removal is a separate, later change.** JP stops reading the envelope from
  local tools in a later release than the one that adds the block format, after
  no tool in this repository writes it, and the changelog announces it.
  From then on, stdout that is still an envelope fails the tool call with an
  error that names the block format.
  It is not handed to the model as text.
- **Upstream MCP tools keep the envelope.** MCP has no content block for a
  question, and JP does not implement MCP elicitation: [RFD 109] omits it, and
  no phase of this RFD adds it.
  A JP-aware MCP tool therefore has no other way to ask a question.
  This RFD does not remove the bridge of [RFD 111], and the `Outcome` type
  remains for as long as that bridge does.

No stored data is involved: an envelope is never written to a conversation.

### JP-controlled resource formatting

When a `resource` block omits `formatted`, JP decides how its text reaches the
model.
The content mapping of [RFD 143] delivers it in the provider's native form where
there is one, and in JP's text layout elsewhere:

- **A provider with a document form** receives the text as it is, in that form,
  titled with the resource's name or URI.
  Anthropic's `document` block is the one such form today.
- **Every other provider** receives the text layout: a line that names the
  resource, then its text in a code fence.

This RFD adds the language tag of that fence, from a conventional
`mimeType`-to-language mapping.
For a resource named `src/main.rs` with `mimeType: "text/rust"`:

````txt
src/main.rs
```rs
fn main() {
    println!("Hello world!");
}
```
````

JP may also add metadata to the name line (such as a line range) or adapt the
layout to model preferences and conversation configuration.

One mapping serves a resource wherever it sits: in a tool result or in a user
message.

## Drawbacks

**`mimeType`-to-language mapping.** Mapping MIME types to code-fence language
tags is a solved problem with existing libraries, but it adds a dependency and
maintenance surface.

**Two input formats during the transition.** `parse_command_output` reads the
block format and the `Outcome` envelope until the envelope is retired for local
tools, and the envelope stays for MCP tools after that.

**Scanning for `question` blocks.** JP must scan the `content` array for
`question` blocks to trigger the inquiry flow, which is more complex than
matching a dedicated `NeedsInput` variant.
Returning context alongside questions justifies the cost.

## Alternatives

### Keep `Outcome` and add a `Resources` variant

Add `Outcome::Resources { items: Vec<Resource> }` alongside `Success`.

**Rejected because:** This duplicates MCP's resource model with a JP-specific
one and leaves `execute_mcp` requiring separate handling.

### Add optional metadata fields to `Outcome::Success`

Keep the existing format but let tools annotate output with resource identifiers
and checksums.

**Rejected because:** Attaching metadata to an opaque string still leaves
formatting to individual tools and cannot decompose multi-resource responses.

### Make local tools full MCP servers

Instead of adopting only the content model, require every local tool to
implement the full MCP protocol (JSON-RPC, `initialize`, `tools/list`,
`tools/call`).

**Rejected because:** A local tool is a simple process that reads CLI arguments,
writes JSON, and exits.
Implementing a full MCP server requires a JSON-RPC stack, lifecycle management,
and an SDK.
The content model provides the value; the transport protocol is unnecessary
overhead for one-shot tools.

### Inquiry as a separate response type

Represent `question` as a top-level response field rather than a content block
type.

**Rejected because:** A tool that has produced partial results and needs input
before continuing must be able to return both in one response (for example,
three completed `resource` blocks followed by a `question` about the fourth).

## Non-Goals

- **Resource deduplication.** This RFD establishes the resource identity
  metadata that deduplication requires, but deduplication logic itself is a
  separate concern.

- **Mandating resource blocks.** Tools may return `text` blocks for any output
  or skip JSON entirely and write plain text to stdout.
  `resource` blocks are optional.

- **Prescribing per-tool migration.** This RFD defines the protocol; whether an
  individual tool returns `resource` or `text` blocks is decided per tool during
  implementation.

- **Stateful tool execution model.** The handle registry,
  `spawn`/`fetch`/`apply`/`abort` actions, and one-shot wrapping are separate
  concerns.
  This RFD defines only the content format that stateful tools use in their
  responses.

- **Audio blocks.** MCP defines an `audio` content block type.
  This RFD does not add it to the format that local and built-in tools write;
  the format can be extended with it later.

- **A tool that returns a file as an image.** The assistant attaches a named
  file using the `add_attachment` tool ([RFD 145]), which records the file as a
  `resource` block.

- **Replacing the `Outcome` bridge for MCP tools.** [RFD 111] stays.
  Giving an MCP tool another way to ask a question is a separate decision.

## Risks and Open Questions

### `mimeType` inference

File-reading tools can infer `mimeType` from the file extension, and HTTP tools
can read the `Content-Type` header.
When a tool has no obvious `mimeType`, omitting the field falls back to a plain
code fence.

### URI canonicalization

Cross-tool and cross-attachment matching requires canonical file URIs so that
`file:///project/./src/../src/main.rs` and `file:///project/src/main.rs` resolve
to the same identity.
JP canonicalizes URIs on receipt by resolving `.` and `..`, normalizing trailing
slashes, and resolving paths relative to the project root.
A file URI is rooted at the workspace, as the URI of an attached file is ([RFD
065]), so the two match and neither depends on where the workspace is checked
out.

### Content block ordering

JP preserves the block order from the tool's response, since a tool returning
mixed `text` and `resource` blocks may rely on a specific sequence (such as an
explanation followed by a resource).

### Image bytes on stdout

A local tool writes an image as base64 inside the JSON on its stdout, so an
image at [RFD 141]'s 5 MB limit is about 6.7 MB of output that JP buffers and
parses.
A tool that returns a larger image pays that cost before JP replaces the image
with a placeholder.

### Malformed content blocks

If a local tool returns JSON with a `content` array containing malformed entries
(such as a `resource` block missing `uri` or an unknown `type` value), JP logs a
warning and skips the malformed block rather than falling back to raw-stdout
parsing.
A response with a valid `content` array is opting into the structured format, so
falling back to raw text would obscure the error.

### Content alongside questions in one-shot tools

Because JP uses only the final invocation's response as the tool call result, a
one-shot tool that returns context blocks alongside a `question` must re-emit
its full output when re-executed with the answer.
This fits stateless processes, which recompute their output on each run, while
still giving the user or LLM context during the inquiry.

### Complex JSON Schema questions in the terminal

Direct terminal prompts cover simple schemas (`boolean`, `string`, `enum`),
while complex schemas fall back to opening the user's editor with a JSON
template.
The editor fallback is awkward for multi-field forms, and a richer terminal form
renderer may be worth adding later.

### Interaction with conversation compaction

When conversation compaction ([RFD 036]) drops old tool response content, it
should retain resource metadata (URIs and `mimeType`s) so resource-level
reasoning remains possible across compacted turns.

## Implementation Plan

### Phase 1: Resource formatting

Implement the `mimeType`-to-language mapping and add the language tag to the
text layout of the content mapping.
Together with that layout, this replaces the per-tool formatting embedded in
individual tools.

It depends on [RFD 143] Phase 3, which adds the content mapping, the text
layout, and the delivery of `formatted` text.

### Phase 2: Local tool parsing

Update `parse_command_output` to read the content block format alongside the
`Outcome` envelope.
No tool has to change.
Parsed `image` blocks are recorded by [RFD 143] and delivered by [RFD 141], so
this phase adds no image handling of its own.

This phase can be merged independently.

### Phase 3: Question blocks and inquiry migration

Update the inquiry system to detect `question` content blocks and trigger the
input flow.
Implement the JSON Schema-to-terminal prompt mapping (`boolean`, `select`,
`text`) with the editor fallback for complex schemas.

This phase depends on Phase 2.

### Phase 4: Tool migration

Mark `jp_tool::Outcome` deprecated, log the warning for an envelope from a local
tool, and move the tools in `.config/jp/tools/` to the block format.
Each tool can move in its own change.

This phase depends on Phase 3, because a tool that asks a question needs
`question` blocks.

### Phase 5: Retire the envelope for local tools

Stop reading the envelope from local tool stdout, and fail a call whose output
is still an envelope.
This ships in a later release than Phase 2, after no tool in this repository
writes the envelope.
The `Outcome` type and the bridge of [RFD 111] remain.

### Phase 6 (deferred): Stateful response envelope

Parse `_meta."computer.jp/status"` and integrate it with the handle registry and
lifecycle management for long-running tools, bridging this RFD's content format
with the stateful execution model.

This phase depends on Phase 3 and [RFD 009].
Because `_meta."computer.jp/status"` is optional and defaults to `stopped`, all
one-shot tools work through Phases 1 to 5 without it.

## References

- [MCP Tools Specification (2025-11-25)]: Defines `CallToolResult` content
  blocks.
- [MCP Resources Specification (2025-11-25)]: Defines resource URIs, content
  types, and annotations.
- [MCP Tasks Specification (2025-11-25)]: Defines the task lifecycle model
  relevant to stateful tool support.
- [RFD 009: Stateful Tool Protocol][RFD 009]: Defines the stateful tool
  execution model whose response content format is specified here.
- [RFD 036: Conversation Compaction][RFD 036]: Defines conversation compaction,
  which interacts with retained resource metadata.
- [RFD 065: Typed Resource Model for Attachments][RFD 065]: Uses the same
  `Resource` type for attachments.
- [RFD 109: In-Process JP MCP Server][RFD 109]: Runs local, built-in, and MCP
  tools, and parses their output.
- [RFD 111: Transitional JP Protocol Bridge for MCP Tools][RFD 111]: Reads the
  `Outcome` envelope from upstream MCP tools.
- [RFD 141: Images in Tool Call Responses][RFD 141]: Checks and delivers the
  images tools return.
- [RFD 142: Shared Content Model][RFD 142]: Defines the content types and the
  MCP-compatible superset rule.
- [RFD 143: Content Blocks in the Conversation Stream][RFD 143]: Records the
  blocks a tool returns.
- [RFD 145: Built-in add_attachment Tool][RFD 145]: Attaches a file as a
  resource.

[MCP Resources Specification (2025-11-25)]: https://modelcontextprotocol.io/specification/2025-11-25/server/resources
[MCP Tasks Specification (2025-11-25)]: https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/tasks
[MCP Tools Specification (2025-11-25)]: https://modelcontextprotocol.io/specification/2025-11-25/server/tools
[RFD 009]: 009-stateful-tool-protocol.md
[RFD 036]: 036-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 067]: 067-resource-deduplication-for-token-efficiency.md
[RFD 094]: 094-built-in-tell_user-tool-for-mid-turn-user-addressed-messages.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 111]: 111-transitional-jp-protocol-bridge-for-mcp-tools.md
[RFD 141]: 141-images-in-tool-call-responses.md
[RFD 142]: 142-shared-content-model.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 145]: 145-built-in-add_attachment-tool.md
