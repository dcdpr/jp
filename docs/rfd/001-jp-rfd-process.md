# RFD 001: The JP RFD Process

- **Status**: Implemented
- **Category**: Process
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2025-07-17
- **Extended by**: [RFD 100][tickets], [RFD 116]
- **Summary**: Establishes a lightweight Request for Discussion process for
  proposing and tracking design decisions with clear lifecycle states.

## Summary

This document establishes the Request for Discussion (RFD) process for JP.
RFDs are short design documents that describe a significant change, such as a
new feature, an architectural shift, or a process change, before implementation
begins.
The goal is to think clearly, communicate intent, and invite early feedback.

## Motivation

JP's `docs/architecture` directory contains detailed system design documents.
Several of these (query stream pipeline, structured output, stateful tool
inquiries, wasm tools) are effectively design proposals: they describe what we
intend to build, why, and how.
However, they have no formal lifecycle to distinguish a proposal under
discussion from an accepted design, or to record when a document has been
superseded.

We want a lightweight process that:

1. Gives design documents a clear lifecycle (draft → discussion → accepted →
   implemented, or abandoned / superseded).
2. Lowers the barrier to proposing rough ideas.
3. Creates a searchable record of decisions and their rationale.
4. Fits our existing Git and pull request workflow.

We do not want a process that adds bureaucracy, requires committee approvals, or
discourages people from writing things down.

## Principles

The RFD process draws on the original IETF RFC spirit, adapted for a small,
fast-moving open-source project.

### Timely over polished

A rough document written now is more valuable than a perfect document written
never.
Keep RFDs concise and direct; a single page is enough.
Clarity of thought matters more than grammar and formatting.

> "Notes are encouraged to be timely rather than polished.
> Philosophical positions without examples or other specifics, specific
> suggestions or implementation techniques without introductory or background
> explication, and explicit questions without any attempted answers are all
> acceptable.
> The minimum length for a note is one sentence."
>
> -- [RFC 3], Steve Crocker, 1969

### Opinionated with options

Propose a specific solution rather than an open-ended menu of choices.
Navigate the problem space, evaluate alternatives, and recommend a direction so
readers see *what* is proposed, *why* it was chosen, and *what else* was
considered.

Ambiguity creates unproductive discussion.
When uncertain, state what you know, what you don't, and what you recommend
given current information.
Spike with code if you need to build confidence.

### Small scope

Keep each RFD focused on a single topic.
Split changes with multiple independent parts across separate RFDs; focused
documents are easier to review and reach consensus faster.

Use the "Non-Goals" or "Future Work" sections to note deferred work without
bloating the proposal.

### Permanent record

Published RFDs are never deleted.
Abandoned RFDs record why they were set aside, and superseded RFDs link to their
replacements.
Future contributors can always read the reasoning behind past decisions.

## When to Write an RFD

Write an RFD when:

- Adding a new feature that affects the architecture or public interface
- Making a significant change to the data model or event system
- Introducing a new dependency, protocol, or integration pattern
- Changing the build, release, or contribution process
- Removing a feature or deprecating an interface
- Proposing a large refactoring
- Seeking structured feedback on a change before investing in code

Do not write an RFD for:

- Bug fixes
- Performance improvements with no architectural change
- Code reorganization that doesn't change behavior
- Small features that fit established patterns
- Documentation updates

When in doubt, start writing.
You will know quickly if an RFD is unnecessary.
The cost of an unnecessary RFD is low; the cost of a misaligned implementation
is high.

## RFD Lifecycle

An RFD moves through the following states:

```
Draft → Discussion → Accepted  → Implemented ┐
                   ↘ Abandoned ↘ Superseded ◄┘
```

Most RFDs follow the happy path from Draft to Implemented.
Proposals withdrawn or rejected during discussion become **Abandoned**, and
accepted or implemented designs replaced by a newer RFD become **Superseded**.

### Draft

A draft is a work in progress on a branch.
It may be incomplete, have open questions, or change significantly before formal
review, though early feedback is welcome.

Drafts live in `docs/rfd/drafts/DNN-slug.md`, where `D` stands for "Draft" and
`NN` is a two-digit slot from `01` to `99`.
Deferring permanent numbering until Discussion prevents speculative cross-draft
dependencies and avoids number gaps from abandoned drafts.

The documentation site build excludes `drafts/`, so authors can commit and
iterate without publishing a public page.
Published RFDs must not link to drafts; the docs build rejects any such link.

Because `Supersedes` preserves an agreed design, it applies only once an RFD
reaches Accepted.
A draft replaced before Discussion is **deleted**.
An unpursued draft can also be deleted, or marked as abandoned with `jp rfd
abandon` if the rationale for rejecting it is worth keeping.

### Discussion

The RFD is complete enough to review.
When the author runs `just rfd-promote DNN` (using the draft ID), the tooling:

1. Assigns the next sequential permanent number.
2. Moves the file from `docs/rfd/drafts/DNN-slug.md` to `docs/rfd/042-slug.md`
   (for example).
3. Updates the document heading.

The author then opens a pull request against `main`, where reviewers discuss the
proposal and the author iterates on feedback.

Discussion has no fixed timeline, though a few days suffice for most RFDs.
If no one reviews the RFD within 48 hours, ask a reviewer directly; if
discussion stalls, resolve the deadlock in a synchronous call or chat.

### Accepted

Once discussion converges and the pull request merges, the RFD represents the
agreed direction and implementation can begin.

An accepted RFD is not immutable.
If implementation reveals minor issues, edit the document in place; for
significant design changes, write a new RFD that supersedes the original.

### Implemented

The feature or change is complete.
This state signals that the RFD describes the current system rather than a plan.

### Superseded

A newer RFD has replaced this design.
The original document remains in the repository as a historical record, with a
**Superseded by** link in its metadata and a matching **Supersedes** link in the
replacement RFD.

Only Accepted or Implemented RFDs can be superseded: unlike an Abandoned RFD, a
Superseded RFD was accepted before a later design replaced it.
A draft replaced before promotion is deleted instead (see [Draft](#draft)).

### Abandoned

The idea was set aside because the problem was solved differently, priorities
changed, or the approach proved infeasible.
The document remains in the repository with a brief note explaining why.

An abandoned RFD opens with a standard notice block:

```markdown
> [!IMPORTANT]
> This RFD is **Abandoned**.
>
> {one-line reason}
>
> {what was carried forward and where it lives now, if anything.}
>
> The original text below is preserved for historical context.
```

If the RFD was split or partially carried into later RFDs, name those successors
in the second paragraph; otherwise, omit that paragraph.

## Document Format

### Filename

Drafts live under `docs/rfd/drafts/` with a two-digit `DNN` draft prefix:

```
docs/rfd/drafts/DNN-short-title.md
```

Promoting a draft to Discussion assigns a zero-padded sequential number (`001`,
`002`, ...) and moves the file to `docs/rfd/`:

```
docs/rfd/042-short-title.md
```

`short-title` is a short, descriptive, lowercase, hyphen-separated slug.
Permanent numbers are never reused; if an RFD is abandoned, its number is
retired.

### Templates

Every RFD has a **Category** that describes its purpose and selects its
template:

| Category     | Template      | Use when                           |
| ------------ | ------------- | ---------------------------------- |
| **Design**   | [`000-design-template.md`] | Proposing a feature or             |
|              |               | architectural change that needs a  |
|              |               | design.                            |
| **Decision** | [`000-decision-template.md`] | Recording a decision: a technology |
|              |               | choice, convention, or policy.     |
| **Guide**    | [`000-guide-template.md`] | Writing how-tos, reference         |
|              |               | material, or contributor-facing    |
|              |               | documentation.                     |
| **Process**  | [`000-process-template.md`] | Defining project workflows,        |
|              |               | policies, or values.               |

All categories share the same numbering scheme, directory, lifecycle, and review
process.
They differ only in structure: a Design includes a design section and
implementation plan, a Decision records concise context, consequences, and the
alternatives it set aside, and a Guide or Process document is free-form.

A Decision has no implementation plan.
File implementation tasks as tickets labelled `relevant-rfd=NNN` under the
tracking ticket once the RFD is accepted, so the plan lives in one place and
moves with the work.
What the decision excludes belongs at the end of its Context section, and what
it enables later belongs in Consequences.

To create a new draft:

```sh
jp rfd draft design "My Feature Title"        # design proposal
jp rfd draft decision "Use TOML for Config"   # decision record
jp rfd draft guide "Attachment Handler Guide" # how-to / reference
jp rfd draft process "Release Process"        # workflow / policy
```

`jp rfd draft` copies the category template to
`docs/rfd/drafts/DNN-my-feature-title.md` using the next available draft slot,
populates the title, author, date, and category, and sets the status to
**Draft**.

**Templates are starting points, not constraints.** Only the metadata header
(Status, Category, Authors, Date) is required by the lifecycle tooling.
Structure the body however it reads best: add sections, write a free-form
document, or omit template sections that genuinely do not apply.
Think twice before skipping a section entirely; a one-sentence Alternatives
section is better than none.

### Metadata Header

All categories use the same metadata:

```markdown
- **Status**: Draft | Discussion | Accepted | Implemented | Superseded | Abandoned
- **Category**: Design | Decision | Guide | Process
- **Authors**: Name <email> (or GitHub handle)
- **Date**: YYYY-MM-DD
- **Extends**: RFD NNN (if this RFD builds on another)
- **Extended by**: RFD NNN (if another RFD builds on this one)
- **Requires**: RFD NNN (if this RFD depends on another)
- **Required by**: RFD NNN (if another RFD depends on this one)
- **Supersedes**: RFD NNN (if applicable)
- **Superseded by**: RFD NNN (if applicable)
- **Summary**: One sentence, written once the RFD has a permanent number
```

#### Summary

Every published RFD requires a one-sentence `Summary` field as the last entry in
its metadata header.
The index pages and the [priority board] display this line, and the docs build
rejects any published RFD without it.
Drafts do not need a `Summary` field until they are promoted to Discussion.

```markdown
- **Summary**: Establishes a lightweight process for proposing and tracking
  design decisions.
```

Unlike the body's `## Summary` section, which introduces the proposal in two or
three sentences, the metadata `Summary` is a single line for index listings.
The docs build only verifies that the field is present, so reviewers should
check that edits to an RFD keep its `Summary` field accurate.

#### Relationships

The `Extends` and `Extended by` fields record permanent design lineage and are
maintained by `jp rfd extend`.
Unlike `Supersedes`, an extending RFD builds on its predecessor while leaving
the original design in effect.

The `Requires` and `Required by` fields record execution prerequisites and are
maintained by `jp rfd require`.
`Requires` only gates promotion on unbuilt dependencies: once a target RFD
reaches `Implemented`, the prerequisite is permanently satisfied, so `jp rfd
require` and the docs build reject `Requires` links to `Implemented` targets.
When an RFD reaches `Implemented`, `just rfd-promote` strips its `Requires`
entries and the corresponding `Required by` back-links from its targets.
Use `Extends` when the relationship should remain recorded after implementation.

Because extending a design also depends on it (`Extends ⊆ Requires`),
`rfd-promote` and the docs build enforce the same promotion gate for both
fields:

- Promoting from **Discussion to Accepted** requires every entry in `Requires`
  or `Extends` to be at status `Accepted`, `Implemented`, or `Superseded`.
- Promoting from **Accepted to Implemented** requires every entry to be at
  status `Implemented` or `Superseded`.

This lets contributors design dependent RFDs in parallel (with multiple RFDs in
`Accepted` at once) without marking an RFD complete before its dependencies are
built.
Because `Extends` implies `Requires`, do not list the same target in both
fields; `jp rfd` and the docs build reject duplicates as well as cycles in the
combined dependency graph.

Drafts can declare `Requires` and `Extends` links, but published RFDs never list
drafts under `Required by` or `Extended by`.
Promoting a draft to Discussion with `rfd-promote` adds the back-links to its
targets.

#### Implementation Tracking

Implementation progress is tracked in [tickets], not in the metadata header.
When `just rfd-promote` advances an RFD from Discussion to Accepted, it offers
to create a tracking ticket labelled `tracking-rfd=NNN`, using the RFD's
Implementation Plan section as the ticket description so you can review it
before creation.
A Decision has no such section; file its tickets under the tracking ticket
instead.

Because accepting an RFD records an agreed direction rather than a commitment to
start building immediately, creating the tracking ticket at promotion time is
optional; you can decline the prompt and run `jp rfd track NNN` later.
An RFD is in development while its tracking ticket has status In Progress.
When work starts, move the ticket on the [ticket board] or run `jp rfd start
NNN` to create the ticket (if needed) and mark it In Progress.
Additional tickets for the RFD use the `relevant-rfd=NNN` label, and the
[priority board] links each RFD to all of its tickets.

Some older RFDs carry a retired `Tracking Issue` field pointing to a GitHub
issue.
New RFDs do not use this field; `jp rfd` reads it only to remind you to close
the GitHub issue when the RFD is superseded or abandoned.

### Writing Style

- **Use present tense and lead with the system.** "Conversations store
  labels..." not "This RFD was created to add..." or "This RFD introduces...".
- **Be direct.** Avoid hedging language such as "it seems," "probably," or "it
  might be worth considering."
  State what you propose and why.
- **Use concrete examples.** A code snippet or data flow diagram is worth a
  paragraph of abstract description.
- **Define terms.** If you introduce a concept, define it where it first
  appears.
- **Keep it short.** If an RFD exceeds 5-6 pages (roughly 2000 words), consider
  splitting it into smaller proposals.

## Process

### Creating an RFD

1. Create a branch for your work.
2. Run `jp rfd draft CATEGORY Your Title` (where `CATEGORY` is `design`,
   `decision`, `guide`, or `process`) to generate
   `docs/rfd/drafts/DNN-your-title.md` from the category template.
3. Write the proposal.
4. Push your branch and iterate until the draft is ready for feedback.

### Opening for Discussion

1. Run `just rfd-promote DNN` to advance the status to **Discussion**, which
   assigns a permanent number and renames the file.
2. Add the `Summary` field to the metadata header.
   The docs build rejects a published RFD without one.
3. Open a pull request against `main` and tag reviewers with context on the
   problem area.
4. Incorporate feedback and update the document as the discussion evolves.

### Accepting an RFD

1. When discussion converges, run `just rfd-promote NNN` to advance the status
   to **Accepted**.
   Every entry in the RFD's `Requires` and `Extends` fields must already be at
   status `Accepted`, `Implemented`, or `Superseded`.
2. Accept the prompt to file the RFD's tracking ticket, or decline it and file
   the ticket when work starts.
3. Merge the pull request.

### After Acceptance

- **Minor updates**: Edit the document directly on `main` via a standard pull
  request; no new RFD number is needed.
- **Significant changes**: Write a new RFD that supersedes the original.
- **Implementation complete**: Run `just rfd-promote NNN` to advance the status
  to **Implemented**.
- **Design extended**: When a new RFD builds on this one, run `jp rfd extend MMM
  NNN` (MMM extends NNN) to record the relationship in both documents.
- **Design depended on**: When a new RFD requires this one as a hard
  prerequisite, run `jp rfd require NNN MMM` (NNN requires MMM) to record the
  dependency in both documents.
- **Design superseded**: Write a new RFD, then run `jp rfd supersede NNN MMM` to
  mark the old RFD as superseded and cross-link both documents.
- **Idea abandoned**: Run `jp rfd abandon NNN "reason"` to mark the RFD as
  abandoned with an explanation.

### Tooling

The `jp-rfd` command plugin ([RFD 116]) provides the `jp rfd` subcommands; run
`jp rfd --help` to list them.
Use `just rfd-promote` to promote RFDs: it wraps `jp rfd promote` and, when
promoting a draft to Discussion, archives any review and triage conversations
named after the draft ID.

| Command                       | Description                              |
| ----------------------------- | ---------------------------------------- |
| `jp rfd draft CATEGORY TITLE` | Create a new draft under `drafts/`.      |
| `just rfd-promote NNN`        | Advance status. Draft → Discussion       |
|                               | assigns a number; Discussion → Accepted  |
|                               | offers the tracking ticket.              |
| `jp rfd track NNN`            | File or refresh the RFD's tracking       |
|                               | ticket and print its ID.                 |
| `jp rfd start NNN`            | Mark the RFD in development by moving    |
|                               | its tracking ticket to In Progress.      |
| `jp rfd stop NNN`             | Move the tracking ticket back to Todo.   |
| `jp rfd extend NNN MMM`       | Record in both documents that RFD NNN    |
|                               | extends RFD MMM. Accepts draft IDs (DNN) |
|                               | on either side.                          |
| `jp rfd require NNN MMM`      | Record in both documents that RFD NNN    |
|                               | requires RFD MMM. Rejects cycles.        |
|                               | Accepts draft IDs (DNN) on either side.  |
| `jp rfd supersede NNN MMM`    | Mark RFD NNN as superseded by RFD MMM in |
|                               | both documents.                          |
| `jp rfd abandon NNN REASON`   | Mark RFD NNN as abandoned with the given |
|                               | reason.                                  |
| `jp rfd renumber NNN [MMM]`   | Renumber an RFD (draft or published) to  |
|                               | `MMM`, or the next available ID, and     |
|                               | rewrite all cross-references.            |
| `rg TERM docs/rfd/`           | Search across all RFD documents.         |
| `jp rfd list [CATEGORY]`      | List RFDs (including drafts) in priority |
|                               | order, optionally filtered by category.  |

## Relationship to Architecture Documents

The `docs/architecture/` directory describes implemented systems, whereas RFDs
propose and record changes:

|               | RFDs (`docs/rfd/`)                  | Architecture Docs (`docs/architecture/`) |
| ------------- | ----------------------------------- | ---------------------------------------- |
| **Purpose**   | Propose a change                    | Describe the current system              |
| **Lifecycle** | Draft → Accepted → Implemented      | Living documents, updated as the system  |
|               |                                     | evolves                                  |
| **Audience**  | Contributors deciding what to build | Contributors understanding what exists   |
| **Scope**     | A specific change or feature        | A subsystem or cross-cutting concern     |

When an RFD is implemented, contributors update the relevant architecture
documents (or add new ones) to reflect the current system, while the RFD remains
as the historical record of the decision.

## FAQ

### What if I'm not sure about the solution?

Write what you know.
State the options you see and which one you lean toward, and use the "Risks and
Open Questions" section to flag uncertainty.
A draft with acknowledged unknowns is more useful than no document at all.

If you need to experiment first, spike with code and write the RFD once you have
a clearer picture.

### How detailed should the design section be?

Detailed enough for a reviewer to evaluate the approach without reading
implementation code, but not so detailed that it becomes an implementation spec.
RFDs describe the "what" and "why" at an architectural level; the code is the
"how" at an implementation level.

The existing architecture documents show the expected level of detail: design
goals in tables, data flow descriptions, component responsibilities, and
migration paths.

### Can I update an accepted RFD?

Yes.
For small corrections (typos, clarifications, minor adjustments discovered
during implementation), edit the document directly.
For changes that alter the fundamental approach, write a new RFD.

### What about the existing architecture documents?

They remain in `docs/architecture/`.
Architecture documents describe the current system, while RFDs capture proposals
and decisions.
See [Relationship to Architecture
Documents](#relationship-to-architecture-documents).

### Do I need approval to merge an RFD?

Follow the project's normal pull request process.
At least one contributor with relevant context should review an RFD before it
merges.
The goal is consensus, not formal sign-off.

### What if my document doesn't fit a template?

Use whatever structure fits the content.
Policy documents, values statements, and process guidelines have their own
natural shape, and the lifecycle tooling requires only the metadata header
(Status, Category, Authors, Date).
See [RFD 002] for an example of a free-form RFD.

-----

## Implementation Plan

This RFD is its own implementation:

1. Create the `docs/rfd/` directory.
2. Add `000-design-template.md`, `000-decision-template.md`,
   `000-guide-template.md`, and `000-process-template.md`.
3. Provide the `jp rfd` lifecycle commands ([RFD 116]) to draft, promote,
   relate, supersede, abandon, and track RFDs, along with `just rfd-promote` in
   the `justfile`.
4. Add this document as `001-jp-rfd-process.md`.
5. Merge via pull request after discussion.
6. Follow this process for future RFDs.

[RFC 3]: https://datatracker.ietf.org/doc/html/rfc3
[RFD 002]: 002-using-llms.md
[RFD 116]: 116-shareable-rfd-ticket-and-site-tooling.md
[`000-decision-template.md`]: 000-decision-template.md
[`000-design-template.md`]: 000-design-template.md
[`000-guide-template.md`]: 000-guide-template.md
[`000-process-template.md`]: 000-process-template.md
[priority board]: priority.md
[ticket board]: ../ticket/board.md
[tickets]: 100-in-repo-ticket-tracking.md
