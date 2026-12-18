# Record attachments on the turn, in one branch

- **Status**: Todo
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

The whole path from today's code to attachments that are recorded once, on the
turn that attached them, as one branch.
It removes the most frequent cause of rejected and dropped reasoning on
Anthropic: an attachment whose content changes rewrites the first user message
of every request (T-1xt7t6v).

**Starts**: now.
It does not wait for RFD 065, 144, or 149 to be accepted, and it goes before RFD
105 phase 1 (T-1zgv8km), which rewrites the same request building.

**Not at the same time as** T-1vczgz9 (a missing `--attach` file), T-219w3jk
(OpenAI audio attachments), or, during step 3, any other change to
`anthropic.rs`: each edits code that steps 2 and 3 rewrite.

## Steps

The branch carries out three tickets in order.
Each holds the checklist of its step.
Where one of them disagrees with this ticket, this ticket decides.

| Step | Ticket    | Work                                                                    |
| ---- | --------- | ----------------------------------------------------------------------- |
| 1    | T-1zgv72v | The `jp_content` crate, with `Resource` and its JSON form               |
| 2    | T-1zgv8kj | Attachment handlers return `Resource`                                   |
| 3    | T-1zgv8kk | Resources are recorded on the `ChatRequest` and rendered in its message |

## End state

- A declared attachment is resolved once: when no recorded resource names its
  declaration, or when the invocation names it with `--attach`.
- Its resources are stored on the `ChatRequest` of that turn.
- Every provider renders a request's resources in that request's message, in the
  forms it uses for attachments today.
- Text, image, and PDF attachments keep working.
- No earlier message of a request changes between two invocations.
- A conversation recorded before this branch records its declared attachments on
  its next turn, and its first message changes once.
- A summary that replaces a turn replaces that turn's attachments with it.
  The summarizer reads them as part of the turn, the model reads the summary,
  and the declaration is not resolved again until `--attach` names it.
  Removing the compaction puts the stored snapshot back in the model's view.

Done when both hold:

- A conversation with a `cmd://date` attachment, continued on a later day, sends
  a first user message identical to the one it sent on the first day.
- `a_changed_attachment_is_a_difference`
  (`anthropic/request_extension_tests.rs`) asserts that the second request
  extends the first.

## Stored form

This is the part that cannot change once conversations hold it.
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

- A request without resources is stored as it is today, with a string `content`.
- A request with resources stores an array: one `text` block, then one
  `resource` block for each resource.
  An array in any other layout fails to load.
- Resource text is base64-encoded at rest, and binary content is a base64
  `blob`.
- `_meta["computer.jp/attachments"]` lists the declarations the resource was
  resolved for, by the URL `attachment_identity` returns for each.
- `name`, `title`, `description`, and `formatted` are optional keys of the
  `resource` object, beside `uri`, and are left out when absent.
  RFDs 065 and 149 call them optional fields without saying where they sit.
- The event has no `resources` key, and the stream gets no `format` entry.

## Not in this branch

| Left out                                              | Until it lands                                                                                      | Lands with                                    |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------------------- | --------------------------------------------- |
| `format` entries and the `request-blocks` requirement | A build without this branch fails on the array with a type error on `content`                       | RFD 144 (T-1zgv72t), without `request-blocks` |
| `ContentBlock` in `jp_content`                        | Nothing: a request reads and writes its fixed layout itself                                         | RFD 149 phases 2 and 3                        |
| MIME types for text resources, and `annotations`      | A text resource is stored without `mimeType`; a binary one keeps the type its handler detects today | RFD 065 phase 2                               |
| `resolve_one` on the handler trait                    | `register_attachment` resolves one declaration with its own handler, as it does today               | RFD 015                                       |
| Removing `Attachment`, renaming the crate's API       | The type stays wherever something still uses it                                                     | RFD 065 phase 4                               |
| The blob store                                        | Snapshots sit inline in `events.json`, binary ones as base64                                        | RFD 066 phase 7                               |
| The content mapping                                   | Providers other than Anthropic keep the XML wrapper for attached text (T-1rpwxhr)                   | RFD 143 phase 5                               |
| Refreshing a snapshot                                 | A snapshot changes only when `--attach` names the attachment again                                  | RFD 065, future work                          |

## Beyond the three checklists

- [ ] Write each request's resources with that request in the ACP transcript
      (`anthropic/acp/transcript.rs`), which writes attachments with the first
      prompt today
- [ ] Count each request's resources with its event in `jp_llm::window`;
      `estimate_overhead_chars` takes the attachment list today
- [ ] Turn `a_changed_attachment_is_a_difference` into a test that the requests
      extend each other
- [ ] Add a fixture of a stored request with a text and a binary resource,
      loaded and written back byte for byte
- [ ] Test a summary of a turn that holds a resource: the summarizer's request
      holds the resource, and the next request holds neither the resource nor a
      new snapshot of it
- [ ] Record a subscription-route conversation that attaches on a later prompt.
      How Claude Code treats a transcript whose later prompts carry document
      blocks is not verified: the recorded ACP tests attach on the first prompt
      only
- [ ] Close T-1zgv72v, T-1zgv8kj, and T-1zgv8kk in this branch
