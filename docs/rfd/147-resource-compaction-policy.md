# RFD 147: Resource Compaction Policy

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Extends**: [RFD 064]
- **Requires**: [RFD 065]
- **Summary**: Adds a compaction policy that strips resources of chosen MIME
  types and sizes from user messages and tool call responses.

## Summary

This RFD adds a resource policy to compaction.
A `Compaction` can replace the resources in its range with placeholders and
leave the messages around them, selected by MIME type and by size.
The policy covers every resource, whatever it holds and wherever it sits: in a
user message or in a tool call response.

## Motivation

A resource is sent to the provider again with every request, for as long as the
conversation lasts:

- An attached text file is sent in full each time.
- An image costs up to 4,784 tokens on Anthropic's high-resolution models.

It also goes stale.
A screenshot shows a page that has since changed, and an attached file has been
edited since it was attached.

The compaction policies of [RFD 064] cannot remove a resource and keep what is
around it, and none of them can select "the PDFs" or "the screenshots":

| Policy     | What it does to a resource                                    |
| ---------- | ------------------------------------------------------------- |
| Reasoning  | Nothing                                                       |
| Tool calls | Removes it with the whole response; nothing in a user message |
| Summary    | Replaces everything in its range, the messages included       |

[RFD 065] leaves how compaction treats attached resources open.

## Design

### What the user sees

A compaction can strip the resources from a range of turns:

```sh
jp conversation compact --resources
jp conversation compact --resources='image/*'
jp conversation compact -k 'rs,type=image/*:..-3'
```

A compaction rule can do the same:

```toml
[[conversation.compaction.rules]]
keep_last = 3
resources = "strip"
```

The table form selects by type and by size:

```toml
resources = { policy = "strip", types = ["application/pdf", "image/*"], over = "64KB" }
```

`jp conversation print --compacted` then shows, and the model reads, one line
where each resource was:

```txt
[resource omitted: file:///project/docs/spec.pdf, application/pdf, 2.1 MB; compacted]
[image omitted: image/png, 2880x1800, 1.2 MB; compacted]
```

The stored events are unchanged, and `jp conversation compact --reset` brings
the resources back.

### What the policy covers

The policy covers every resource ([RFD 142]): content brought in from outside
the conversation, whatever it is.
Three kinds of block hold one:

| Block      | Holds                                              |
| ---------- | -------------------------------------------------- |
| `resource` | A file, a page, a command's output; text or binary |
| `image`    | An image a tool returned without a URI             |
| `audio`    | Audio a tool returned without a URI                |

Each is matched by its MIME type and its size, and nothing else about it
matters: not the kind of block, not who brought it in.

A `text` block is not a resource.
A `resource_link` names a resource without holding its content, so there is
nothing to compact.

The policy covers a resource wherever it sits:

| The block is in      | It got there because                                                          |
| -------------------- | ----------------------------------------------------------------------------- |
| A user message       | The user attached it ([RFD 065])                                          |
| A tool call response | A tool returned it ([RFD 143]), `add_attachment` included ([RFD 145]) |

### The policy

`Compaction` gains a fourth policy, alongside the summary, reasoning, and tool
call policies:

```rust
pub struct Compaction {
    // ...

    /// Policy for resources.
    /// Ignored when `summary` is set.
    ///
    /// An `over` threshold on the spec limits the policy to resources larger
    /// than that size.
    pub resources: Option<PolicySpec<ResourcePolicy>>,
}

#[serde(tag = "policy", rename_all = "snake_case")]
pub enum ResourcePolicy {
    /// Replace each matching resource with a placeholder.
    Strip {
        /// MIME type patterns a resource has to match.
        /// Empty matches every resource.
        types: Vec<String>,
    },
}
```

- **Stripping replaces the block, not the event.** The text of a user message
  stays, and so do a tool call and the other blocks of its response.
- **The placeholder keeps the identity.** It names the URI, the MIME type, and
  the size, so the model knows what was there and the assistant can attach it
  again.
- **`types` matches the MIME type.** A pattern is compared with the whole MIME
  type, without regard to case, and `*` matches any run of characters.
  `image/*` matches every image, and `application/*json` matches
  `application/json` and `application/ld+json`.
  A resource without a MIME type counts as `text/plain` when its content is
  text, and as `application/octet-stream` otherwise.
- **`over` compares each resource's size in bytes.** As with the other policies,
  a resource of exactly the threshold is left alone.
- **`None` leaves resources as they are**, so an earlier compaction's policy
  still applies.
- **The latest compaction wins**, as it does for the other policies.
  For each event, the latest compaction that sets a resource policy decides,
  whole: a later policy with narrower `types` replaces an earlier broader one
  for the turns both cover, and does not add to it.
- **A summary supersedes it** for the turns the summary covers.
- **It covers whole turns**, as every policy on a `Compaction` does.

### Resources and the tool call policy

The two policies are independent, and each does what it says:

| The user asks to compact  | What is compacted                                                 |
| ------------------------- | ----------------------------------------------------------------- |
| The PDF resources         | Every PDF in range, in user messages and in tool call responses   |
| The tool calls of a range | Every call in range, as today, with any resources in its response |
| Both                      | The union                                                         |

- **A resource a tool returned is not skipped** by the resource policy.
- **A tool call that returned a resource is not skipped** by the tool call
  policy.
  That policy has no mode that keeps a response's resources.
- **When both apply to one response**, the result does not depend on the order:
  what the tool call policy replaced holds no resource for the resource policy
  to strip.
- **Each `over` measures its own item.** The resource policy measures one
  resource; the tool call policy measures a response with its payloads ([RFD
  143]).

### Rules, flags, and the DSL

A compaction rule is written in three places, and each gains the policy:

| Where                               | Form                                                      |
| ----------------------------------- | --------------------------------------------------------- |
| `conversation.compaction.rules`     | `resources = "strip"`, or a table with `types` and `over` |
| `jp conversation compact`           | `--resources[=TYPES]`, with `--over`                      |
| The inline DSL, `-k` or `--compact` | `rs` or `resources`, with `type=` and `over=`             |

**The flag.** `TYPES` is a comma-separated list of patterns.
`--over` applies to it as it does to the other policies.
The flag has no short form: `-r` is `--reasoning`.

**The DSL.** The policy takes the options a DSL policy takes, after a comma:

```sh
jp query -k 'rs,type=image/*,type=application/pdf,over=64kb:..-3'
```

- `type=PATTERN` adds one pattern and can be repeated.
  A list in one value is not possible, because a comma separates options.
- `over=SIZE` is the threshold every DSL policy accepts.

A policy written as a string elsewhere, such as a `--cfg` value, uses the same
options: `resources=strip,type=image/*`.

**`+` in the DSL.** The DSL joins policies with `+`, so a pattern there cannot
contain one: `type=image/svg+xml` is read as a second policy named `xml`, and is
rejected.
`*` stands in for it, as in `type=image/svg*`.
A rule in configuration and the `--resources` flag take a `+` as written.

A rule still yields one `Compaction`.
The resource policy is one more of the policies it can carry, and everything
that applies rules applies this one with them.

### Compatibility

A stored `Compaction` without `resources` reads as one with no resource policy,
so existing conversations are unaffected.

The policy is a required addition under [RFD 144], named `resource-compaction`.
A build that ignored the field would deliver again what the user compacted, and
drop the policy when it saves.
A conversation whose compactions carry the policy names the requirement in a
`format` entry, and a build that does not implement it refuses to load the
conversation.

JP writes the policy only on a compaction whose range holds a resource the
policy matches.
On any other compaction the policy would change nothing, and the compaction is
written without it.
A rule or a flag that asks for the policy in a conversation without resources
therefore adds neither the field nor the requirement.

That makes the `format` entry enough on its own.
A conversation that carries the policy holds a resource, and so it stores a user
message or a tool call response in the array form, which no build from before
[RFD 144] can load.
Without this rule, such a build would load a text-only conversation that carries
the policy, ignore the field, and drop it on save.

## Drawbacks

- **It does not reach the turn in progress.** A compaction covers whole turns,
  so a turn in which the assistant attaches forty screenshots carries all forty
  until it ends.
  Tool results have the same limit today, and lifting it is a change to
  compaction ranges for every policy, outside this RFD (T-1rn0qp6).
- **Two policies can remove one resource.** A resource in a tool call response
  is within reach of the resource policy and of the tool call policy.
- **A later policy replaces an earlier one.** Stripping PDFs after stripping
  every resource brings the images of the shared turns back.
  The other policies stack the same way.
- **One more policy** on every rule, on the command line, and in the DSL.
- **Stripping resources invalidates the prompt cache** from the first of them.

## Alternatives

### Cover only attachments

An earlier version of this RFD covered the resources the user and the assistant
attached, and left other tool output to the tool call policy.
Rejected because the selection is by kind of content, not by how it arrived: a
request to compact every PDF should not skip a PDF returned by a tool.

### Split the tool call policy into text and resources

The tool call policy could strip a response's text and keep its resources, or
the reverse.
Rejected because a request to compact the tool calls of a range would then leave
something behind unless both halves are named.
The resource policy already expresses "the resources, and not the text".
"The text, and not the resources" has no known use, and can be added as a mode
if one appears.

### Let a DSL pattern contain `+`

The DSL could treat a `+` as a separator only when a policy name follows it, so
that `type=image/svg+xml` reads as one pattern.
Rejected because the meaning of a `+` would then depend on what comes after it,
and a pattern that ends in a policy's name would be split without an error.
`*` already reaches every type a `+` would spell out.

### A stream entry of its own

An earlier version of this RFD stored resource compaction as a separate stream
entry that named a range of events, so that it could end inside the turn in
progress.
Rejected because it is a second compaction mechanism alongside `Compaction`,
with its own ranges, its own entry, and its own rule.
If compaction has to reach into a running turn, that is a change to the ranges a
`Compaction` covers, for every policy.

### Images only

Rejected because a text resource has the same costs: it is sent again with every
request, and it goes stale.
`types` narrows the policy to images where that is wanted.

### A mode of the tool call policy

`tool_calls = "strip-resources"` would need no new field.
Rejected because resources also sit in user messages, which the tool call policy
does not touch.

### A window applied when the request is built

Deliver only the most recent resources and turn the rest into placeholders while
projecting the stream, with nothing recorded.
Rejected because the Compacted View would depend on constants in the running
build instead of on what the stream records, which [RFD 141] also rejects.

## Non-Goals

- **Compacting inside a running turn.** T-1rn0qp6 tracks it.
- **A default rule.** JP ships no rule that strips resources; a workspace or
  persona configures one.
- **Selecting by who brought a resource in, or by URI.** `types` and `over` are
  the selectors.
- **Compacting a superseded snapshot.** Stripping the older snapshot of a URI
  when a newer one is recorded is left to [RFD 065] and deduplication.
- **Resizing images** to make them cheaper to keep.

## Risks and Open Questions

- **Bytes, not tokens.** `over` compares bytes, and what an image costs follows
  its dimensions.
  A 200 KB screenshot and a 2 MB one can cost the same.
- **Resources outside a message.** [RFD 135] stores resource snapshots on a
  decision, which is neither a user message nor a tool call response.
  Whether the policy reaches them depends on how that RFD delivers them.
- **The DSL name.** `r` is taken by reasoning, and `rs` is a starting choice.
- **Glob matching.** `*` matches any run of characters, which is wider than the
  `type/*` form of an HTTP media range.
  `image*` matches every image type, and would match any other type whose name
  starts that way.

## Implementation Plan

### Phase 1: The policy

Add `ResourcePolicy` to `Compaction`, apply it when the Compacted View is built,
and write the policy and the `resource-compaction` requirement when the range
holds a resource the policy matches.
Add a fixture of a text-only conversation compacted with a resource policy: it
is written without the field, and a build from before this RFD loads it and
writes it back unchanged.
It applies to tool call responses ([RFD 143] Phase 3) and to user messages ([RFD
065] Phase 3).

### Phase 2: Rules, flags, and the DSL

Add `resources` to `CompactionRuleConfig`, the `--resources` flag, and the DSL
policy with its `type` and `over` options.

Depends on Phase 1.

## References

- [RFD 064]: Compaction and its policies.
- [RFD 065]: The user's attachments, as resources in the user message.
- [RFD 135]: Decisions, which store resource snapshots.
- [RFD 141]: Image delivery and provider limits.
- [RFD 142]: The content types, and where content sits.
- [RFD 143]: Content blocks in tool call responses.
- [RFD 144]: Stored format compatibility, and the `format` entry.
- [RFD 145]: The `add_attachment` tool.

[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 135]: 135-jp-decide.md
[RFD 141]: 141-images-in-tool-call-responses.md
[RFD 142]: 142-shared-content-model.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 145]: 145-built-in-add_attachment-tool.md
