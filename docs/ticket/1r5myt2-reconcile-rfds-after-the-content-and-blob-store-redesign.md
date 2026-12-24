# Reconcile RFDs after the content and blob store redesign

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-24
- **Label**: domain=conversation
- **Label**: domain=storage
- **Label**: domain=tooling
- **Label**: relevant-rfd=066
- **Label**: relevant-rfd=148
- **Label**: relevant-rfd=149
- **Label**: relevant-rfd=143
- **Label**: relevant-rfd=144
- **Label**: relevant-rfd=145
- **Label**: relevant-rfd=146
- **Label**: relevant-rfd=147
- **Label**: type=task

The work on images in tool call responses reordered the RFDs around content:

| Order | RFD     | Role                                                                   |
| ----- | ------- | ---------------------------------------------------------------------- |
| 1     | RFD 144 | Stored format compatibility rule and the `format` entry                |
| 1     | RFD 149 | Shared content model: the types, the crate, the superset rule          |
| 2     | RFD 065 | Attachments as resources; requires 149                                 |
| 3     | RFD 066 | Blob store; requires 149, 144, and 065                                 |
| 4     | RFD 143 | `ToolCallResponse` records content blocks; requires 149, 066, 144, 065 |
| 5     | RFD 148 | Image validation and delivery; requires 143                            |
| 5     | RFD 058 | Tool output format; requires 143                                       |
| 5     | RFD 146 | Access grants for built-in tools; extends 076                          |
| 6     | RFD 145 | `add_attachment` tool; requires 148, 065, and 146                      |
| 7     | RFD 147 | Resource compaction policy; requires 065, extends 064                  |

RFD 065 moved ahead of the blob store on 2026-12-08, so that attachments stop
changing the first user message without waiting for it (T-1xt7t6v).
It stores snapshots inline and keeps each adapter's attachment rendering; RFD
066 Phase 7 and RFD 143 Phase 5 take the snapshots over.

The review that produced this order found smaller mismatches in other RFDs.
None of them blocks the RFDs above, and each item can be picked up on its own.
An item that turns into a design discussion becomes its own ticket or RFD.

Related tickets: T-1v8kzf9 (RFD 066's two blob stores), T-1rn0qp6 (compaction
inside a running turn), T-1rpwxhr (escaping in `text_attachments_to_xml`), and
T-1r5myt3 (a tool for ranking RFDs).

## Stale against the new RFDs

- [ ] RFD 067: reads checksums from `BlobContent::Ref`, which 066 no longer has;
      by default 066 keeps a payload of 4 KiB or less inline with no digest,
      while 067 deduplicates from 300 bytes
- [ ] D55: hooks into `BlobContent::Ref` and `resolve`; 066 replaced both with
      `Payload` and hydration in the storage layer
- [ ] RFD 011 and RFD 009: sketch `ToolCallResponse` with a string `result`;
      align with RFD 143, and store 011's `notifications` in a form RFD 144
      allows
- [ ] D68: addresses a tool response's `content` as one string; under RFD 143 it
      is a string or an array
- [ ] D49: exports a conversation as one JSON envelope; with RFD 066 an export
      carries the conversation's blobs
- [ ] RFD 137: defines link files as plain text; RFD 148 links an image file
- [ ] D12: say how the attachment size policy treats images, alongside RFD 148's
      5 MB limit for tool-returned images
- [x] RFD 094: Phase 4 depends on built-in tools returning content blocks, which
      RFD 149 Phase 2 adds
- [ ] RFD 078: adds `config` and `unset` to `Outcome::Success` and keeps a
      string `ToolCallResponse`; align with RFD 058 and RFD 143
- [ ] D17 and D50 each add a field to `Compaction`; say how under RFD 144, as
      RFD 147 does with its `resource-compaction` requirement
- [ ] RFD 135: stores `Resource` snapshots on `Decision` events, outside any
      message; say how the content mapping (RFD 143) and the resource compaction
      policy (RFD 147) reach them
- [ ] RFD 078: says built-in tools receive no context; RFD 146 gives them one
- [ ] RFD 107: lists RFD 066's garbage collection sweep among its users; 066 has
      no background sweep
- [ ] D03, D55, and D56: refer to RFD 066's garbage collection; 066 removes a
      blob with its last reference and leaves the rest to `jp doctor`
- [ ] RFDs 148, 143, and 147: a placeholder or a stripped resource changes an
      earlier message of a request, which each RFD weighs as a prompt cache
      cost; on Claude models with preserved thinking it also drops the reasoning
      after that message (T-1xt7t6v)
- [ ] RFDs 058, 149, and 143: the example URI `file:///project/src/main.rs`
      reads as an absolute path; a file URI is rooted at the workspace (RFD 065)

## Needs a decision

- [ ] D47 and RFD 094 both show the user something else than the assistant;
      decide whether D47 becomes audience-annotated blocks
- [ ] D56 exists to avoid the old 065/066/067 gate, which is gone; check whether
      D03 replaces it
- [ ] D32 defines a second `Blob` type, `jp_trace::Blob`; rename one or share
      the store
- [ ] D10 describes execution code that RFD 109 replaced; rewrite it or abandon
      it
- [ ] RFD 111 is built through RFD 109 and still in Discussion; promote it or
      record why not
- [ ] MCP tools can only ask a question through the `Outcome` bridge of RFD 111;
      RFD 058 keeps the bridge, and nothing replaces it yet

## Decided

- [x] Stored format compatibility: RFD 144 holds the rule, and RFDs 066, 143,
      and 147 name their requirements (`blobs`, `response-blocks`,
      `resource-compaction`).
      RFD 065 names none: its array form shipped before any version of `jp` read
      `format` entries (T-24t2b2p)
- [x] RFD 065 requires only 149; RFDs 066 and 143 require 065 and each take over
      attached resources in a phase of their own
- [x] RFD 065: attached resources are stored as content blocks in the request's
      `content`, with no `resources` key, so an older build fails to load such a
      request and cannot drop them on save
- [x] RFD 065: a declaration is identified by its canonical URL, each recorded
      resource names the declarations it was resolved for, and file URIs are
      rooted at the workspace
- [x] RFD 145 declares an attachment only when the recorded response still holds
      the resource, so content edited out of a result is not read back
- [x] RFD 066 keeps the last copy of a blob on a machine while a conversation in
      either root references it
- [x] RFD 147 writes the policy only on a compaction whose range holds a
      resource it matches, so a text-only conversation never carries it
- [x] RFD 149 Phase 1 moves `Resource` and gives it a JSON form; `ContentBlock`
      moves in Phase 2, once questions are out of it
- [x] RFD 148 keeps a request under the provider's request size limit
- [x] RFD 143 Phase 5 keeps each adapter's native forms for attached binary
      content, such as a PDF
- [x] RFD 058: both output formats are read, tools move one at a time, and the
      `Outcome` envelope is retired for local tools in a later release
- [x] RFD 145 holds the tool RFD 065 once described in a phase of its own:
      `add_attachment`, which requires 065
- [x] RFD 145 reaches RFD 076's `access.fs` rules through RFD 146, which extends
      076
- [x] Text resources: the content mapping (RFD 143) delivers one in the
      provider's native form, a `document` block on Anthropic, and in the text
      layout elsewhere; RFD 058 adds the language tag to that layout
- [x] RFD 147: the policy is a required addition under RFD 144, so an older
      build refuses the conversation; reaching the turn in progress is T-1rn0qp6
- [x] RFD 146 extends RFD 076, so 146 and 145 cannot be Implemented before 076
      is.
      The board leaves 076 where it was, below both; the last section says how
      that resolves

## Once the RFDs land

- [ ] RFD 125: add `image_input` to the per-provider `models` table
- [ ] RFD 110: qualify image blocks in replayed tool results on the ACP flow
- [ ] `debug_app_screenshot`: have the assistant attach the returned path with
      `add_attachment` (RFD 145), or return an `image` block after RFD 058 Phase
      2, and update its summary and the `debug-app` skill
- [ ] Glossary: add Content Block, Resource, Content Mapping, Blob, and
      Placeholder when their RFDs are implemented; the Attachment and Compaction
      entries need updating then too
- [ ] Attachment handlers expand and read in one step (`Handler::get`), which is
      why `add_attachment` (RFD 145) takes one file per call; a step that lists
      files first would let it take directories and globs
- [ ] Trace one Safari MCP `screenshot` call.
      As this project uses the tool, the caller names a path and the tool saves
      the PNG there; nobody has traced a call to confirm it.
      If it also returns an `image` block, RFD 148 alone covers Safari (RFD
      145's open question)

## After the RFD 076 split merges

Another branch splits `access.net` out of RFD 076 into an RFD of its own.
The branch that adds RFDs 143 to 149 merges first, and the branch that splits
076 handles the overlap when it follows.
RFD 076, its tracking ticket T-0gm2pey, and 076's place on the board are left to
that branch.

That branch reported the following on 2026-11-25.
It was not pushed then, so none of it was checked against its files:

- RFD 076 is Implemented there and off the board, and T-0gm2pey is Done.
- RFD 076 has no `Required by` line there.
- Every compiled access policy carries RFD 075's `.jp` rule.
- `access.runtime` and `access.sandbox` exist there.

RFD 146 reverses RFD 076's rule that the `'*'` access block skips built-in tools
("Declared versus inherited grants" in 076, commit `4060b4446`).
RFD 076 points at that with a TIP, placed after the paragraph that ends "see
Declared versus inherited grants":

```md
> [!TIP]
> [RFD 146] makes built-in tools follow access grants: a built-in tool receives
> the same `Context`, an `access` block on it is accepted, and the `*` defaults
> apply to it.
> MCP tools are unchanged.
```

- [ ] RFD 076: it lists RFD 146 on its `Extended by` line, with the TIP above
      and the link reference
- [ ] RFD 146: name the RFD that holds the network rules in the risk about
      `access.net`
- [ ] RFD 146: say what `access.runtime` and `access.sandbox` do on a built-in
      tool, where they mean nothing.
      Proposed: an error when declared on a named built-in tool, and skipped
      when a built-in tool inherits them from `'*'`, which is how RFD 076 treats
      a grant a tool cannot consume
- [ ] RFD 146: say that a built-in tool is held to RFD 075's `.jp` rule once it
      receives a `Context`, and check that "no policy" still reads right
