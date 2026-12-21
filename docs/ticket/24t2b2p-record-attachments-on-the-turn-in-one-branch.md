# Record attachments on the turn, in one branch

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: package=jp_attachment
- **Label**: package=jp_cli
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=149
- **Label**: type=task
- **Parent**: T-1zgtyw4

Implement attachment recording on the turn that attached them in a single
branch.
This removes the most frequent cause of rejected and dropped reasoning on
Anthropic, where a changing attachment rewrites the first user message of every
request (T-1xt7t6v).

**Starts**: now.
It does not wait for RFD 065, 144, or 149 to be accepted, and it goes before RFD
105 phase 1 (T-1zgv8km), which rewrites the same request building.

**Not at the same time as** T-1vczgz9 (a missing `--attach` file), T-219w3jk
(OpenAI audio attachments), or any other change to `anthropic.rs` during step 3,
because each edits code that steps 2 and 3 rewrite.

## Steps

The branch implements three tickets in order.
Each ticket holds the checklist for its step.
Where a step ticket disagrees with this ticket, this ticket takes precedence.

| Step | Ticket    | Work                                                              |
| ---- | --------- | ----------------------------------------------------------------- |
| 1    | T-1zgv72v | Create the `jp_content` crate with `Resource` and its JSON format |
| 2    | T-1zgv8kj | Return `Resource` from attachment handlers                        |
| 3    | T-1zgv8kk | Record resources on `ChatRequest` and render them in that message |

## End state

- A declared attachment is resolved once: when no recorded resource names its
  declaration, or when the invocation names it with `--attach`.
- Its resources are stored on the `ChatRequest` of that turn.
- Every provider renders the resources of each request in that request message
  using its existing attachment format, ahead of the request's text.
  Attachments precede the text of the first message today, and Anthropic
  recommends documents above the question.
  RFD 065 stores the text first; that is the stored layout only.
- Text, image, and PDF attachments keep working.
- No earlier message of a request changes between two invocations.
- A conversation recorded before this branch records its declared attachments on
  its next turn, and its first message changes once.
- A summary that replaces a turn also replaces the attachments on that turn.
  The summarizer reads those attachments as part of the turn, the LLM reads the
  summary, and the declaration is not resolved again until `--attach` names it.
  Removing the compaction puts the stored snapshot back in the LLM's view.

Done when both hold:

- A conversation with a `cmd://date` attachment, continued on a later day, sends
  a first user message identical to the one it sent on the first day.
- `a_changed_attachment_is_a_difference`
  (`anthropic/request_extension_tests.rs`) asserts that the second request
  extends the first.

## Stored format

This format is durable once persisted in conversations.
RFD 065 ("Stored format") defines it:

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

- A request without resources keeps a string `content` field.
- A request with resources stores an array: one `text` block, then one
  `resource` block for each resource.
  An array in any other layout fails to load.
- Resource text is base64-encoded at rest, and binary content is a base64
  `blob`.
- `_meta["computer.jp/attachments"]` lists the declarations the resource was
  resolved for, by the URL `attachment_identity` returns for each.
- `name`, `title`, `description`, and `formatted` are optional keys on the
  `resource` object alongside `uri`, and are omitted when absent.
  RFDs 065 and 149 call them optional fields without saying where they sit.
- The event has no `resources` key, and the stream gets no `format` entry.

## Not in this branch

| Omitted                                               | Until it lands                                                                                | Lands with                                    |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------------- | --------------------------------------------- |
| `format` entries and the `request-blocks` requirement | Older versions of `jp` fail on the array form with a type error on `content`                  | RFD 144 (T-1zgv72t), without `request-blocks` |
| `ContentBlock` in `jp_content`                        | `ChatRequest` reads and writes its fixed layout directly                                      | RFD 149 phases 2 and 3                        |
| MIME types for text resources, and `annotations`      | Text resources omit `mimeType`; binary resources keep the MIME type detected by their handler | RFD 065 phase 2                               |
| `resolve_one` on the handler trait                    | `register_attachment` continues to resolve each declaration with its own handler instance     | RFD 015                                       |
| Removing `Attachment` and renaming the crate API      | The type stays wherever something still uses it                                               | RFD 065 phase 4                               |
| The blob store                                        | Snapshots sit inline in `events.json`, binary ones as base64                                  | RFD 066 phase 7                               |
| The content mapping                                   | Providers other than Anthropic keep the XML wrapper for attached text (T-1rpwxhr)             | RFD 143 phase 5                               |
| Refreshing a snapshot                                 | A snapshot changes only when `--attach` names the attachment again                            | RFD 065, future work                          |

## Beyond the three checklists

- [x] Write each request's resources with that request in the ACP transcript
      (`anthropic/acp/transcript.rs`), replacing the current behavior of writing
      attachments on the first prompt
- [x] Count each request's resources on its own event in `jp_llm::window`
      instead of passing the attachment list to `estimate_overhead_chars`
- [x] Update `a_changed_attachment_is_a_difference` to assert that the second
      request extends the first
- [x] Add a fixture of a stored request with a text and a binary resource,
      loaded and written back byte for byte
- [x] Test summarizing a turn that holds a resource: the summarizer request
      includes the resource, and the next request includes neither the resource
      nor a new snapshot of it
- [x] Record a subscription-route conversation that attaches a resource on a
      later prompt.
      Recorded ACP tests currently attach only on the first prompt, so Claude
      Code's handling of document blocks on later prompts is unverified
- [x] Close T-1zgv72v, T-1zgv8kj, and T-1zgv8kk in this branch

## Comments

-----

- **From**: jp
- **Date**: 2026-12-21T13:47:52Z

The end state names one rule that had no checklist item: each provider sends a
request's resources ahead of its text.

#1497 implements it in all eight providers.
A test pins the order for Anthropic, for OpenAI, and for the shared helper that
Cerebras, Ollama, and the OpenAI-compatible providers use.
Google and OpenRouter build the message themselves and have no unit test for the
order; T-26e2ad4 adds one to each.
