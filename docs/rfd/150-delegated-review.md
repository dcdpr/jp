# RFD 150: Delegated Review

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-08
- **Extends**: [RFD 136], [RFD 140]
- **Summary**: Lets a model propose anchored review comments that the reviewer
  endorses or dismisses before sending a pass.

## Summary

A reviewer can delegate a review to a model before writing comments of their
own.
The model reads the tracked files, earlier passes, and existing comments, then
**proposes** anchored comments.
The reviewer triages each proposal, endorsing or dismissing it with an optional
note, before sending a pass to the assistant.
The assistant sees an endorsed comment as authored by the delegate and endorsed
by the reviewer, and sees a dismissed comment only when the reviewer explicitly
shares it for an opinion.

## Terminology

- **Delegated review**: a turn in which a model reviews tracked files on the
  reviewer's behalf and proposes comments.
  It submits nothing to the assistant and records no verdicts.
- **Delegate**: the model running a delegated review in its own conversation.
- **Proposal**: a comment written by a delegated review that the reviewer must
  endorse or dismiss.
  It remains attributed to the delegate regardless of the reviewer's answer.
- **Endorse**: the reviewer's decision to include a proposal (and any reviewer
  note) in the next pass to the assistant.
- **Dismiss**: the reviewer's decision to exclude a proposal from passes, unless
  the reviewer shares it to ask for the assistant's view.
- **Profile**: a named configuration for running a delegated review, such as
  `rfd` or `security`.

Other terms (review, pass, comment, draft, suggestion, verdict) follow [RFD
136].

## Motivation

[RFD 136] lets a reviewer send comments to the assistant that wrote the files,
and [RFD 140] provides a browser interface for writing them.
Every comment still has to originate from the human reviewer.

Model-assisted review already exists outside the review engine.
`just rfd-review` runs a single `jp query` under `personas/rfd-reviewer` and
returns a long response grouped into buckets, referring to sections by name in
prose so the reviewer has to cross-reference the output against the file.
`just pr-review` anchors comments to lines in a pull request diff, but those
comments live on GitHub, separate from workspace review snapshots and threads.
The review engine already supports both exact range anchors and persistent
threads across file versions.

Delegated review brings model findings directly into the review engine as
anchored comments that the reviewer triages before submitting a pass.
Nothing a delegate writes reaches the assistant until the reviewer answers it,
and every comment sent in a pass distinguishes who wrote the finding from who
endorsed it.

## Design

### What the reviewer sees

#### Browser

The header adds **Review with…** beside **Send**.
When one profile is configured, the button displays its label directly (`Review
with RFD review`); when multiple profiles exist, it opens a profile picker.
Selecting a profile opens a composer for an optional message to the delegate,
such as "Focus on the Security section".

While a delegated review is running, the header displays `Delegated review 1
running`, and **Stop** replaces both **Send** and **Review with…** (matching
pass execution).
Proposals appear as the delegate writes them through existing page polling.

Each proposal has a distinct highlight style on its anchored passage.
Its card lists the profile label as the author (`RFD review`), displays `From
delegated review 1, waiting for your answer`, and offers two actions that each
open a composer for an optional note:

- **Endorse**: marks the proposal for the next pass, with the note attached
  under it.
- **Dismiss**: closes the proposal and keeps the note as context for future
  delegated reviews.
  A **Share with the assistant** checkbox includes the dismissed proposal in the
  next pass to ask for the assistant's opinion on the dismissal.

Dismissed proposals are hidden with resolved comments and offer a **Reopen**
action.

While proposals are pending, a bar under the comments panel heading offers
**Endorse all** and **Dismiss all**, using the same note composer (and share
checkbox for dismissals).
Each bulk action applies only to the proposals currently displayed for the
active file, sent by ID in the request so any proposal written after the last
poll waits until the reviewer sees it.
The panel also displays the latest delegated review outcome and closing message,
with earlier runs collapsed beneath it.
While any proposal is pending, **Send** is disabled and shows the remaining
count (`3 proposals to endorse or dismiss`).

#### CLI

```sh
$ jp review delegate R-1h4k2m9 --profile rfd -m "Focus on the Security section."
Delegated review 1 on a new conversation, jp-c17650000000.
#4  proposed  docs/rfd/150-delegated-review.md:42:5-42:31: This contradicts the Store section.
#5  proposed  docs/rfd/150-delegated-review.md:88-90, suggestion: Shorter.
Delegated review 1 completed: 2 proposals.
Endorse or dismiss them before the next pass: `jp review endorse --all R-1h4k2m9`, or `jp review dismiss --all R-1h4k2m9`.

$ jp review endorse R-1h4k2m9#4 -m "And name the section."
Endorsed R-1h4k2m9#4.
$ jp review dismiss R-1h4k2m9#5 --share -m "I think the length is right."
Dismissed, and shared with the assistant, R-1h4k2m9#5.
$ jp review submit R-1h4k2m9
```

Passing `--all R-1h4k2m9` answers every pending proposal.
`jp review show` marks each proposal with its delegated review number and the
reviewer's answer.
`jp review profiles` lists configured profiles, their labels, and the default.

### Delegated reviews are not passes

A pass submits drafts, binds the review to a conversation, receives verdicts,
and is the diff baseline for the next pass.
A delegated review does none of these, so `review.json` stores it in its own
`delegations` array and tracks profile conversations in `delegates`:

```json
"delegations": [
  {
    "number": 1,
    "profile": "rfd",
    "author": "Jane Doe <jane@example.com>",
    "created_at": "2026-12-08T10:00:00Z",
    "version": 3,
    "message": "Focus on the Security section.",
    "conversation": "jp-c17650000000",
    "ended": {
      "outcome": "completed",
      "at": "2026-12-08T10:03:00Z",
      "version": 3,
      "answer": "Two findings, both in the Store section."
    }
  }
],
"delegates": { "rfd": "jp-c17650000000" }
```

The `ended` field reuses the pass `Ended` record and outcome values, and a
delegated review left without an outcome is recorded as `interrupted`.
A delegated review acquires the `.pass` lock for its entire run so a delegate
cannot read files while a pass is editing them.
Starting a delegated review snapshots a new version when the working tree has
changed, matching `submit`.

### Proposals

#### Schema and lifecycle

A proposal is a comment on the reviewer side (`role: "reviewer"`), authored
under the profile label, with a `proposal` record tracking its delegated review
and the reviewer's answer:

```json
{
  "number": 4,
  "role": "reviewer",
  "author": "RFD review",
  "proposal": { "delegation": 1, "endorsed_at": "2026-12-08T10:05:00Z" },
  "anchor": { "version": 3, "path": "docs/rfd/150-delegated-review.md", "range": "42:5-42:31" },
  "body": "This contradicts the Store section.",
  "replies": [{ "role": "reviewer", "author": "Jane Doe <jane@example.com>", "body": "And name the section." }]
}
```

Two new statuses, `proposed` and `dismissed`, join `draft`, `open`, and
`resolved`.
Proposal status follows the reviewer's answer:

| Answer            | Status      | Next pass behavior                    |
| ----------------- | ----------- | ------------------------------------- |
| none yet          | `proposed`  | Refused                               |
| endorsed          | `draft`     | Sent with any reviewer note           |
| dismissed, shared | `draft`     | Sent with note, asking for an opinion |
| dismissed         | `dismissed` | Omitted                               |

Answering records `endorsed_at` or `dismissed_at` (plus `shared` when set) and
appends any note as a reviewer reply.
Dismissed proposals remain in the review record, and reopening one returns it to
`proposed`.
Each note is bound to the specific answer it accompanied.
If a dismissed proposal is reopened, its dismissal note stays in the thread
history and is not sent with a later answer.

Proposal text is immutable: the reviewer cannot edit or withdraw it before a
pass sends it, and a pending proposal cannot receive other replies or be
resolved.
A reviewer who wants to phrase a point differently adds a note or writes their
own comment.

Proposals anchor to the version recorded when the delegated review started, not
to the live working tree when the tool runs.
This keeps the line numbers in the delegate prompt valid even if the reviewer
saves a file during the run.

Submitting a pass (including with `--only`) is refused while any proposal is
`proposed`, reporting how many proposals remain.
Starting another delegated review while proposals are pending is allowed, so a
reviewer can run `rfd` and `security` back to back and triage both together.

#### Reply proposals

A proposal can reply in an existing thread instead of opening a new one, letting
the delegate answer an assistant reply in place.
A reply proposal sets `reply_to` to the target comment number, shares its
anchor, and goes through the same endorse or dismiss flow.

When a pass sends a reply proposal, the engine moves it into the target thread
as a delegate reply (preserving its `proposal` record and original number),
followed by any reviewer note, and reopens the thread if it was resolved.
The original proposal number is retired and resolves to the target thread when
referenced.
In the pass message, the reply appears under `#### Reply by rfd's delegated
review, endorsed by the reviewer`, followed by `#### The reviewer's note`.

### Delegate conversations

A delegated review never runs in the review pass conversation, because reviewer
instructions and delegate reasoning must stay out of the author's context.
Passes also refuse to run in a delegate conversation.

Each profile gets one conversation per review, created on its first run (titled
`Review R-1h4k2m9: <title> (rfd)`) and reused on later runs so the delegate
retains context across iterations.
The `delegates` map links each profile name to its conversation ID.
Because a delegate turn writes no files, ending a run records no new version.

Every run applies the profile `cfg` after the standard plugin options forwarded
to passes (`assistant`, `max_chars`, `dir`).
On an existing conversation, the host records only the diff as a config delta,
so an unchanged profile writes nothing and added or updated settings take effect
on the next run.
Settings removed from a profile remain in the conversation until negative config
deltas ([RFD 070]) support recording removals.

### Prompts and instructions

#### Delegated review prompt

The first run in a delegate conversation includes each tracked file in full with
line numbers, plus every existing comment and thread (including drafts and
proposals from other runs) so the delegate does not repeat prior findings:

````markdown
# Review R-1h4k2m9, delegated review 1 (rfd)

Focus on the Security section.

## docs/rfd/150-delegated-review.md (version 3)

```
 1 | # RFD 150: Delegated Review
[...]
```

## Comments

### R-1h4k2m9#2 at 150-delegated-review.md:12-14, draft

> - **Status**: Draft

The date is wrong.
````

Later runs in the same conversation include the diff since the previous run in
that conversation, followed by the status of the delegate's prior proposals
(waiting, endorsed, dismissed, shared, sent).
Every run includes all comments and their full threads in their current state,
including the delegate's own proposals with reviewer notes and assistant
replies.
Because threads change in place, sending only new entries would miss dismissal
reasons and ongoing discussion.

#### Pass messages

In both pass messages and delegated review prompts, a proposed comment states
its origin and the reviewer's answer in its heading, such as `R-1h4k2m9#4 at
docs/a.md:42:5-42:31, by rfd's delegated review, endorsed by the reviewer` or
`dismissed by the reviewer, who asks for your view on the dismissal`.
In pass messages, any reviewer note appears under `The reviewer's note`, keeping
the delegate's finding distinct from the reviewer's endorsement.

#### Configuration instructions

`review.toml` instructs the assistant that an endorsed comment means the
reviewer stands behind the problem raised, not necessarily the proposed fix
(which the assistant evaluates alongside its own options).
It also instructs the assistant that a shared dismissal asks only for an opinion
(`decline` if it agrees, `ask` if it thinks the delegate had a point) without
modifying files.

`jp review init DIR` writes `delegate.toml` beside `review.toml`.
It defines a system prompt instructing the delegate to review on the reviewer's
behalf, propose findings with `review_propose`, edit no files, and finish with a
short summary, along with tool settings enabling the three tools below.
The prompt also tells the delegate to keep the persona review criteria while
dropping any written-report layout (headings, numbered sections) in favor of one
proposal per finding, opening the proposal body with the category name when the
persona classifies findings.
A profile includes `delegate.toml` alongside a persona in its `cfg`.

### Tools

#### `review_propose`

Writes a proposal:

| Parameter    | Type             | Meaning                                                                                   |
| ------------ | ---------------- | ----------------------------------------------------------------------------------------- |
| `review`     | string           | The review, `R-1h4k2m9`.                                                                  |
| `path`       | string, optional | Tracked file; targets the whole review when omitted.                                      |
| `lines`      | string, optional | Line or lines, `42` or `42-45`, in the version the run started with.                      |
| `quote`      | string, optional | Text occurring once in `lines`, to narrow the proposal to it.                             |
| `body`       | string           | Markdown.                                                                                 |
| `suggestion` | string, optional | Replacement text for the range, which makes the proposal a suggestion.                    |
| `comment`    | string, optional | Comment ID (`R-1h4k2m9#4`) to reply in; cannot be combined with a location or suggestion. |

`review_propose` is accepted only from the conversation of the delegated review
currently running on that review.
It enforces `delegate.max_chars` (2000 by default) on `body`, allowing room for
findings with reasoning.

#### `review_show`

Returns review comments and threads, passes and delegated reviews with their
outcomes and closing messages, and version history (or a single thread in full
when given `comment`).

When called from the review pass conversation, `review_show` returns only what
passes have sent: no pending or dismissed proposals, no unsent drafts or draft
replies, and no delegated reviews.
The author sees a delegate comment only once a pass sends it, and never sees
unshared dismissals.
The delegate conversation, CLI, and browser see the full review.

#### `review_diff`

Returns the unified diff between two versions or across a pass, for all tracked
files or a single file, matching `jp review diff`.

#### Access and initialization

Both `review_show` and `review_diff` are accepted from the pass conversation and
from delegate conversations, and `review.toml` enables them beside the existing
pass tools.
Profile personas supply any additional read tools the delegate needs, such as
the file and git reading tools in `personas/rfd-reviewer`.

`jp review tools init DIR` writes the three new tool definitions alongside the
existing three, disabled until a configuration enables them.
`review_comment` remains unchanged for assistant comments.

### Configuration

```toml
[plugins.command.review.options.delegate]
# The profile `jp review delegate` and the browser pick when none is named.
default = "rfd"

# Maximum characters in a proposal body. 2000 by default.
max_chars = 2000

[plugins.command.review.options.delegate.profiles.rfd]
label = "RFD review"
cfg = ["personas/rfd-reviewer", "review/delegate"]

[plugins.command.review.options.delegate.profiles.security]
label = "Security"
cfg = ["personas/security-reviewer", "review/delegate"]
```

A profile `cfg` selects the model and settings like any JP configuration.
An unnamed delegated review uses `default`, or the sole profile when only one is
configured.

The browser and CLI always name a profile, never arbitrary configuration paths.
Letting an HTTP request choose raw configurations would allow any caller
reaching the server port to run arbitrary turn settings, violating the same
boundary enforced for passes.
When no profile is configured, the browser hides **Review with…** and `jp
review delegate` explains how to add one.

### HTTP API

| Endpoint                                               | Description                                                                                        |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------------------- |
| `POST /api/reviews/{id}/delegations`                   | Start a delegated review: `{ "profile": "rfd", "message": "…" }`, both optional.                   |
| `POST /api/reviews/{id}/stop`                          | Accepts `delegation` beside `pass` to name what to stop, and responds with its `kind`.             |
| `POST /api/reviews/{id}/comments/{n}/endorse`          | Endorse a proposal: `{ "note": "…" }`, optional.                                                   |
| `POST /api/reviews/{id}/comments/{n}/dismiss`          | Dismiss a proposal: `{ "note": "…", "share": true }`, both optional.                               |
| `POST /api/reviews/{id}/comments/{n}/reopen`           | Return a dismissed proposal to `proposed`.                                                         |
| `POST /api/reviews/{id}/proposals/endorse`, `/dismiss` | Endorse or dismiss the listed proposals, or all pending proposals; accepts `note` and `share` too. |

`GET /api/reviews/{id}` reports a running delegated review like a running pass
(adding `kind` to `running`), lists `delegations` beside `passes`, and includes
the `proposal` record on each proposal.
Each poll also returns configured profiles (name and label) alongside the review
rather than inside it, so profile edits reach an open page without modifying the
review.

### Surfaces

Each operation is exposed on the surfaces used by its side of the review:
reviewer actions in the CLI and browser, assistant and delegate actions in
tools.

| Operation                                   | CLI                                | Browser                          | Tools                                   |
| ------------------------------------------- | ---------------------------------- | -------------------------------- | --------------------------------------- |
| List profiles                               | `profiles`                         | Profile picker                   | None (only the reviewer starts a run)   |
| Start a delegated review                    | `delegate`                         | **Review with…**                 | None (tools cannot start a turn)        |
| Stop a delegated review                     | Ctrl-C where it runs               | **Stop** (where the server runs) | None (tools cannot stop a turn)         |
| Propose a comment or reply in a thread      | None (delegate only)               | None (delegate only)             | `review_propose`                        |
| Endorse or dismiss, with note and sharing   | `endorse`, `dismiss -m`, `--share` | Card and composer                | None (reviewer action only)             |
| Bulk endorse or dismiss                     | `--all`                            | **Endorse all**, **Dismiss all** | None (reviewer action only)             |
| Reopen a dismissed proposal                 | `reopen`                           | **Reopen**                       | None (reviewer action only)             |
| Read delegated reviews and closing messages | `show`                             | Review panel                     | `review_show` (from delegate side only) |

Two rules account for the empty cells.
First, a tool runs as a short-lived process closed after `init` ([RFD 136]), so
no tool can start or stop a turn.
Second, the reviewer acts as the gate between delegate findings and the
assistant, so no tool can answer a proposal.

## Drawbacks

- **Proposals block passes.** A reviewer who wants to send their own comments
  must answer pending proposals first, because a pass cannot send unread text.
- **Delegate wording is immutable.** A reviewer cannot edit a proposal in place
  and must add a note or write a separate comment instead.
- **External file tools read the live working tree.** The prompt and
  `review_propose` use the starting version, but any file-reading tool from the
  persona sees edits saved during the run.
- **Larger `review.json`.** Each review file grows by one record per delegated
  review plus the history of every proposal.

## Alternatives

### A pass with a side

[T-1r5ydxf] suggested tagging each pass with the side it runs for.
That forces every pass consumer to branch on which pass carries files or diffs,
what gets submitted, which conversation binds the review, and which pass creates
a version.

### Plain drafts

Writing delegate findings directly as reviewer drafts is simpler, but it makes
unread findings indistinguishable from reviewed ones and sends both under the
reviewer's name on the next pass.

### Keep and discard

An alternative model treats proposals as editable drafts that the reviewer
either keeps (turning them into the reviewer's own drafts) or discards and
deletes.
Keeping a proposal under the reviewer's name makes the assistant treat a model's
suggested fix as the reviewer's own choice, discarding leaves no record for
future runs or the assistant to discuss, and editing obscures what the delegate
actually wrote.
Endorsing and dismissing keeps both voices distinct and on the record.

### Run the delegate in the review conversation

Sharing the review pass conversation saves tokens because the files are already
loaded, but it mixes reviewer and author instructions and exposes delegate
reasoning to the author.

### One delegate conversation for all profiles

Profiles differ in persona and model, and conversations pin their configuration
([RFD 141]), so each profile needs its own conversation.

### A role parameter on `review_comment`

Sharing one tool across both sides prevents configuration from granting each
side only its own tool.
Proposals also accept suggestions, whereas assistant comments do not.

### Raw configurations in requests

Allowing callers to pass arbitrary config paths instead of profile names is
rejected for the same security reason passes reject them.
Profiles expose the needed choices safely through configuration.

## Non-Goals

- **Delegates editing files.** Delegates only propose comments; the assistant
  edits files during a pass.
- **Automatic endorsement or submission.** Proposals always require explicit
  reviewer triage before a pass.
- **Concurrent pass and delegated review execution.** The `.pass` lock
  serializes both.
- **Migrating `just rfd-review` and `just pr-review`.** Moving those recipes
  onto delegated reviews is tracked in [T-1r5ydxf] after this lands.

## Risks and Open Questions

### Duplicate findings

The delegate receives all existing comments and its own dismissed proposals, but
nothing prevents it from proposing the same point twice.
If duplicates occur often, a follow-up can reject proposals whose range overlaps
an existing pending proposal.

### Prompt size

Every run includes all threads in full, and the first run includes all tracked
files.
Reviews with long histories may eventually need thread summaries, relying on
`review_show` for full detail.

### Persona fit

`personas/rfd-reviewer` asks for a response under numbered headings.
`delegate.toml` instructs the delegate to keep the persona review criteria and
drop its layout, avoiding duplicate personas.
Early live runs will show whether models follow that override reliably; if not,
dedicated reviewer persona variants are the fallback.

## Implementation Plan

### Phase 1: Engine and CLI

Add delegated reviews, proposals, `proposed` and `dismissed` statuses, and pass
refusal to the model and store.
Add `jp review delegate`, `endorse`, `dismiss`, `reopen`, and `profiles`; add
`review_propose`, `review_show`, and `review_diff`; and generate `delegate.toml`
in `jp review init`.
Completes the end-to-end terminal workflow and is mergeable on its own.

### Phase 2: Server

Add the delegation and proposal HTTP endpoints, `kind` on `running`, profile
metadata in review responses, and stop/shutdown handling for delegated reviews
matching passes.
Depends on Phase 1.

### Phase 3: Browser UI

Add **Review with…** and its composer, running state and disabled button
handling, proposal highlights and triage cards with notes, bulk actions, and the
disabled **Send** indicator.
Depends on Phase 2.

### Phase 4: Workspace profiles

Configure an `rfd` profile in `.jp/config.toml` with a reviewer persona that
files findings as proposals, unblocking [T-1r5ydxf] to migrate `just
rfd-review`.
Depends on Phase 1.

## References

- [RFD 070: Negative Config Deltas][RFD 070]
- [RFD 136: Review Engine for Workspace Files][RFD 136]
- [RFD 140: Browser Frontend for the Review Engine][RFD 140]
- [RFD 141: Conversations Resolve from Their Stored Config][RFD 141]
- [T-1r5ydxf: Run `just rfd-review` through the review engine][T-1r5ydxf]

[RFD 070]: 070-negative-config-deltas.md
[RFD 136]: 136-review-engine-for-workspace-files.md
[RFD 140]: 140-browser-frontend-for-the-review-engine.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[T-1r5ydxf]: ../ticket/1r5ydxf-run-just-rfd-review-through-the-review-engine.md
