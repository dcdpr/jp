# RFD 150: Delegated Review

- **Status**: Implemented
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-08
- **Extends**: [RFD 136], [RFD 140]
- **Summary**: Lets a model propose anchored review comments that the reviewer
  endorses, refers, or dismisses before sending a pass.

## Summary

A reviewer can hand a review to a model before writing comments of their own.
The model reads the files, earlier passes, and existing comments, and
**proposes** comments.
The reviewer answers each proposal by endorsing, referring, or dismissing it
(with an optional note), and only then sends a pass to the assistant.
The assistant reads an endorsed comment as backed by the reviewer, a referred
comment as a finding to evaluate without editing files (or to act on, when the
reviewer allows edits), and a dismissed comment only when the reviewer shares it
for an opinion.
An **automated review** runs delegated reviews and passes in rounds, without
waiting on the reviewer in between, until a stop rule ends it.

## Terminology

- **Delegated review**: a turn in which a model reviews a review's files on the
  reviewer's behalf and proposes comments.
  It submits nothing to the assistant and records no verdicts.
- **Delegate**: the model running a delegated review, in a conversation of its
  own.
- **Proposal**: a comment a delegated review wrote, which the reviewer endorses,
  refers, or dismisses.
  It stays the delegate's comment whatever the answer.
- **Endorse**: the reviewer's answer that the next pass sends a proposal to the
  assistant, with the reviewer's note under it.
- **Refer**: the reviewer's answer sending a proposal to the assistant to
  evaluate, or to edit files when edits are allowed, without the reviewer
  endorsing the finding.
- **Dismiss**: the reviewer's answer that a proposal stays out of the passes,
  unless the reviewer shares it for the assistant's view.
- **Profile**: a named configuration a delegated review runs under, such as
  `rfd` or `security`.
- **Automated review**: a sequence of rounds started by the reviewer, recorded
  with its settings, runs, and end reason.
- **Round**: one delegated review followed by one pass that sends its referred
  proposals.

The other terms (review, pass, comment, draft, suggestion, verdict) are those of
[RFD 136].

## Motivation

[RFD 136] lets a reviewer send comments to the assistant that wrote the files,
and [RFD 140] lets them write those comments in a browser.
Every comment still starts with the reviewer.

The project already reviews with models outside the engine: `just rfd-review`
runs one `jp query` under `personas/rfd-reviewer` and returns a long answer
sorted into buckets, and `just pr-review` queues comments on a GitHub review.
The RFD reviewer names the sections it means in prose, so the reviewer reads its
answer beside the file to decide which findings to keep.
The PR reviewer anchors its comments to lines of the pull request's diff, but
they live on GitHub, apart from the snapshots and threads of a workspace review.
The engine holds both: comments anchored to exact ranges, and the threads and
versions they sit in.

A delegated review puts the model's findings where the reviewer works: on the
passages they concern, as comments the reviewer answers the way the assistant
answers the reviewer's own.
Nothing a delegate writes reaches a pass until the reviewer has answered it, and
what reaches the assistant says who wrote it and who stood behind it.

## Design

### What the reviewer sees

In the browser, the header gains **Review with…** beside **Send**: a button
naming the profile when one is configured (`Review with RFD review`), and a
picker of profiles when several are.
It opens a composer for an optional message to the delegate, such as "Focus on
the Security section".

While the delegated review runs, the header shows `Delegated review 1 running`,
and **Stop** takes the place of both **Send** and **Review with…**, as it takes
the place of **Send** while a pass runs.
Proposals appear as the delegate writes them, through the polling the page
already does.

Each proposal is highlighted on its passage in a style of its own.
Its card names the profile's label as its author (`RFD review`), says `From
delegated review 1, waiting for your answer`, and offers three actions, each
opening the composer for an optional note:

- **Endorse**: the next pass sends the proposal, with the note under it.
- **Refer**: the next pass sends the proposal, with the note under it, for the
  assistant to evaluate.
  The reviewer has not judged the finding, and the assistant changes nothing for
  it until the reviewer asks ([Referred proposals](#referred-proposals)).
  An **Evaluate only** checkbox, checked by default, prevents the assistant from
  editing files; unchecking it refers the proposal with edits allowed.
- **Dismiss**: the proposal stays in the review, closed, with the note as the
  reason the delegate's next run reads.
  A **Share with the assistant** checkbox sends it with the next pass for the
  assistant's opinion on the dismissal.

The delegate's text is never edited: a reviewer who would put the point
differently says so in the note, or writes a comment of their own.
A dismissed proposal is hidden with the resolved comments, and **Reopen**
proposes it again.

While proposals wait, a row under the comments panel heading offers **Endorse
all**, **Refer all**, and **Dismiss all**, each opening the same composer for a
note on every proposal, and the checkbox for a dismissal.
Each acts on the proposals the panel lists for the file shown, which the browser
names in its request: a proposal the delegate wrote after the page last polled
is left for the reviewer to see first.
The panel shows how the latest delegated review ended, opening to its closing
message, with earlier ones folded under it.
While one waits, **Send** is disabled and says why (`3 proposals to answer`).

From the terminal:

```sh
$ jp review delegate R-1h4k2m9 --profile rfd -m "Focus on the Security section."
Delegated review 1 on a new conversation, jp-c17650000000.
#4  proposed  docs/rfd/150-delegated-review.md:42:5-42:31: This contradicts the Store section.
#5  proposed  docs/rfd/150-delegated-review.md:88-90, suggestion: Shorter.
#6  proposed  docs/rfd/150-delegated-review.md:157: The lock is taken too late.
Delegated review 1 completed: 3 proposals.
Endorse, refer, or dismiss them before the next pass: `jp review endorse --all R-1h4k2m9`, `jp review refer --all R-1h4k2m9`, or `jp review dismiss --all R-1h4k2m9`.

$ jp review endorse R-1h4k2m9#4 -m "And name the section."
Endorsed R-1h4k2m9#4.
$ jp review refer R-1h4k2m9#6 -m "Is it?"
Referred R-1h4k2m9#6.
$ jp review refer R-1h4k2m9#7 --edit
Referred, with edits allowed, R-1h4k2m9#7.
$ jp review dismiss R-1h4k2m9#5 --share -m "I think the length is right."
Dismissed, and shared with the assistant, R-1h4k2m9#5.
$ jp review submit R-1h4k2m9
```

`--all R-1h4k2m9` answers every proposal waiting, and `jp review show` marks
each proposal, the run that proposed it, and the reviewer's answer.
`jp review profiles` lists the configured profiles, their labels, and the
default, as the browser's picker offers them.

### Delegated reviews are not passes

A pass submits drafts, binds the review to a conversation, and is answered with
verdicts; the next pass diffs against it.
A delegated review does none of this, so it is its own record in `review.json`
rather than a pass with a field saying which side it runs for:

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

`ended` reuses the pass's `Ended` record and outcomes.
A delegated review takes the review's `.pass` lock for its whole run, exactly as
a pass does, so the two never overlap: a delegate reading the files while the
assistant edits them would anchor proposals to text that is already gone.
A delegated review left without an outcome is recorded `interrupted` the same
way a pass is.

Starting one records a new version when the working tree changed, as `submit`
does.

### Proposals

A proposal is a comment on the reviewer's side of the review, authored by the
delegate under its profile's label, with a record of the delegated review that
wrote it and the reviewer's answer:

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

Its status follows the answer:

| Answer            | Status      | The next pass                                  |
| ----------------- | ----------- | ---------------------------------------------- |
| none yet          | `proposed`  | is refused                                     |
| endorsed          | `draft`     | sends it, with the note                        |
| referred          | `draft`     | sends it, with the note, for an evaluation     |
| referred, editing | `draft`     | sends it, with the note, to act on             |
| dismissed, shared | `draft`     | sends it, with the note, asking for an opinion |
| dismissed         | `dismissed` | omits it                                       |

`proposed` and `dismissed` are two statuses beside `draft`, `open`, and
`resolved`.
Answering records `endorsed_at`, `referred_at`, or `dismissed_at` (and `shared`
on a dismissal, or `edit` on a referral), and adds the note, when there is one,
as the reviewer's reply; a pass sends the note with the proposal.
Nothing is removed: a dismissed proposal stays in the review, and reopening it
proposes it again.
A note goes with the answer it was written on: the note on a dismissal that was
reopened stays in the thread, and no pass sends it with a later answer.
The delegate's text can't be edited or withdrawn before a pass sends it, and a
proposal takes no other reply and can't be resolved while it waits.

A proposal can reply in an open thread instead of opening one: the delegate
answers the assistant's reply to an earlier finding where the assistant gave it.
It carries `reply_to`, the thread's comment, sits on that comment's anchor, and
is answered as any proposal is.
The pass that sends it moves it into that thread as a reply by the delegate,
keeping its `proposal` record and the number it had, followed by the reviewer's
note, and sends the thread in its place; a resolved thread opens again.
The proposal's number is retired, and naming it says the thread it went to.
In the pass's message the reply reads `#### Reply by rfd's delegated review,
endorsed by the reviewer`, and the note under it `#### The reviewer's note`.

`Review::submit` refuses a pass while any proposal waits, `--only` included,
naming how many.
A delegated review may start while proposals from another one wait: running
`rfd` and then `security`, and triaging both, is the expected use.

Proposals are anchored to the version the delegated review started with, not to
the working tree when the tool is called, so the line numbers the delegate read
in its prompt stay valid even if the reviewer saves the file during the run.

### Referred proposals

When a reviewer is unsure whether a finding holds, they refer the proposal.
The next pass sends the proposal and any reviewer note under a heading that says
`referred by the reviewer for evaluation`.
Until the assistant replies, the pass also includes a line under that heading
stating that the reviewer has not judged the finding and that the assistant must
not edit files until the reviewer requests the change.
The pass message carries that instruction directly because `review.toml` belongs
to the workspace, and a file generated by an earlier version of `jp-review` has
no instructions for referred comments.

`review.toml` tells the assistant that the reviewer does not stand behind a
referred comment.
The assistant checks the finding against the files and edits nothing for it.
It replies `decline` when the finding doesn't hold, or `suggest` when it does,
with the change it would make (the delegate's fix or a better one) as a
suggestion on its reply ([RFD 136]).
The reviewer then decides, from the comment card or the terminal:

- **Apply** writes the suggested change to the file and resolves the comment.
- **Reject** leaves the file as it is and resolves the comment.
- **Reply** questions the suggestion.
  The next pass sends the reply, and the assistant answers with another
  suggestion or an explanation.

The assistant replies `ask`, describing the change in words, when the change
spans multiple ranges or cannot be expressed as a single replacement.
It doesn't reply `accept` or `amend`, because those verdicts signal that a file
was edited: `review_reply` records their `lines` as the modified range, and `jp
review resolve --accepted` resolves comments carrying `accept`.

`review_apply` refuses a referred suggestion until the assistant has replied to
it, and applies it once the reviewer replies in the thread.

A referral and a shared dismissal are both sent without the reviewer's
endorsement, and differ in what the reviewer says.
Sharing a dismissal says the reviewer disagrees with the finding and asks
whether the assistant does too.
Referring says the reviewer has no view yet.
The delegate's next run sees which answer the reviewer chose.

A referral can allow edits (`jp review refer --edit`, `edit` in the request, or
unchecking **Evaluate only** in the browser).
The assistant then judges the finding as it judges a reviewer comment: it edits
files when the finding holds and replies with any verdict, or declines and
explains why.

| Refer         | Assistant behavior                                        | Used by                         |
| ------------- | --------------------------------------------------------- | ------------------------------- |
| without edits | evaluates and replies `decline` or `suggest`              | the reviewer, by default        |
| with edits    | judges the finding and edits when it agrees (any verdict) | automated reviews, the reviewer |

The heading reads `referred by the reviewer, with edits allowed`, or `referred
by automated review 1, unanswered by the reviewer` when referred by an automated
review, and the line under it allows edits.
That line is embedded in the pass message for the same reason as the
evaluation-only instruction: an older `review.toml` forbids editing files for
all referred comments.
`review_apply` applies a suggestion referred with edits without requiring a
prior evaluation reply.

### Automated reviews

On a first review of a fresh draft, the reviewer often refers every proposal and
submits a pass several times in a row.
An automated review runs those rounds without waiting on the reviewer between
rounds.
Each round runs a delegated review under the selected profile, refers its
proposals unread with edits allowed, and submits a pass.
Proposals are referred rather than endorsed because the reviewer has not read
them.
Draft comments written by the reviewer before starting go out with the first
pass.

```sh
$ jp review automate R-1h4k2m9 --profile rfd --max-rounds 5
Automated review 1: up to 5 rounds, the assistant may escalate.
Round 1: delegated review 2.
#4  proposed  docs/rfd/150-delegated-review.md:42:5-42:31: This contradicts the Store section.
Round 1: pass 3 starts in 5s. Ctrl-C stops the automated review.
#4  accept    Fixed: it names the Store section.
Round 2: delegated review 3 starts in 5s. Ctrl-C stops the automated review.
Automated review 1 ended after 2 rounds: delegated review 3 proposed nothing.
Versions 4 to 6: `jp review diff R-1h4k2m9 --from 4 --to 6`.
```

A review can run multiple automated reviews over its lifetime, one at a time,
each numbering its rounds from 1.
Starting an automated review is refused while a pass or delegated review is
running.
Proposals that wait for the reviewer's answer are referred with those of round
1's delegated review.

#### The record

`review.json` stores automated reviews under `automations`:

```json
{
  "number": 1,
  "author": "Jane Doe <jane@example.com>",
  "created_at": "2027-01-04T10:00:00Z",
  "profile": "rfd",
  "max_rounds": 10,
  "escalate": true,
  "version": 4,
  "runs": [
    { "round": 1, "kind": "delegation", "number": 2 },
    { "round": 1, "kind": "pass", "number": 3 }
  ],
  "next": { "round": 2, "kind": "delegation", "at": "2027-01-04T10:06:05Z" },
  "ended": { "reason": "nothing_proposed", "at": "2027-01-04T10:09:00Z", "version": 6 }
}
```

`runs` records each run with its round number rather than pairing one delegated
review with one pass, so a round can hold additional runs later without a format
change.
`next` identifies the scheduled next run for CLI and browser countdowns; it is
omitted while a run is active and after the automated review ends.
`ended.comments` lists the comment numbers associated with the end reason:
escalated comments or comments left unanswered by a pass.
`ending` holds the reason to end with once the active run finishes, set when the
reviewer changes the review during that run.

State lives in the store because tool calls and CLI commands run as separate
processes sharing only the store: `review_reply` checks escalation rules against
the store, and reloaded browser tabs or restarted servers read active state from
it.

The driving process holds the review `.automation` lock for the duration of the
automated review.
Because `.pass` is released between runs, `.automation` distinguishes a waiting
automated review from an abandoned one.
A command that finds an unfinished automated review with `.automation` unlocked
marks it `interrupted`, matching abandoned pass recovery.

#### Stop rules

A single pure function (`automation::step`) computes the next action for an
automated review: run a delegated review, refer its proposals, run a pass, wait,
or stop with a reason.
Both `jp review automate` and `jp review serve` call `automation::step`, keeping
stop rules in one place and testable without a host.

| Reason             | When                                                                      |
| ------------------ | ------------------------------------------------------------------------- |
| `nothing_proposed` | A delegated review proposed nothing, and no comments await the assistant. |
| `declined_twice`   | Every assistant verdict in two consecutive rounds is `decline`.           |
| `max_rounds`       | The maximum number of rounds completed.                                   |
| `escalated`        | The assistant replied `escalate` to a comment.                            |
| `cancelled`        | The reviewer cancelled the countdown or stopped an active run.            |
| `taken_over`       | The reviewer changed the review.                                          |
| `run_failed`       | A run did not complete or could not start.                                |
| `unanswered`       | A pass left at least one sent comment without an assistant reply.         |
| `interrupted`      | The server shut down or the driving process exited.                       |

`declined_twice` gives the delegate one round to respond: after the assistant
declines every comment, the delegate can reply in the threads, and the automated
review ends if the assistant declines every comment again.

#### What the models are told

Every run started by an automated review includes an `Automated review` section
directly in its prompt:

- the current round and maximum rounds, and that the reviewer does not read
  between rounds;
- for the delegate, that proposals go to the assistant unread and the assistant
  may edit files to address them;
- for the assistant, whether `escalate` is enabled and what it does;
- when three or fewer rounds remain after the current one, how many remain (`Two
  rounds remain after this one.`), and on the final round that it is the last.

`review.toml` and `delegate.toml` each include a paragraph covering automated
reviews.

The assistant replies `escalate` ([RFD 136]) to a comment too significant to
settle without the reviewer.
Escalation is a verdict rather than a tool so an automated review's setting does
not linger in the conversation afterwards.

#### Countdown and stopping

A delay of `automate.delay_secs` precedes every run after the first, including
round 1's pass, giving the reviewer a final window before any files are edited.
Stopping during a countdown ends the automated review immediately; stopping
during an active run interrupts that run first.
Stopping an automated review's active run by its own number also ends the
automated review.
Ctrl-C applies the same behavior in `jp review automate`.
On shutdown, the server stops any active run and marks each driven automated
review as `interrupted`.

#### Taking over

The reviewer switches between reviewing by hand and an automated review at any
time, and neither direction loses a comment or a proposal.

Any change the reviewer makes to the review ends a running automated review as
`taken_over`: adding, editing, moving, or resolving a comment, answering a
proposal, approving a passage, marking a file read, recording a version, or
starting a pass or a delegated review.
Reading the review changes nothing.
Between runs the automated review ends with that change.
While one of its runs is in flight, the run finishes and the automated review
ends then, without starting another.

The rule is enforced where reviews are written.
Every write to the store names who makes it, the reviewer or a run, and a write
by the reviewer ends the automated review in the same transaction, before the
change itself.
No command or endpoint can change a review and leave its automated review
running, and a version the reviewer's own action records is not counted among
the automated review's changes.
A change the review refuses ends it all the same: the reviewer acted, and
nothing else of the refused change is written.

When an automated review ends for any reason, the proposals it referred that no
pass sent wait for the reviewer's answer again.
The reviewer endorses, refers, or dismisses them as any proposal, and **Send**
is held back until they do.

The process that drives an automated review learns of a change made by another
process from the store: while it waits for a run to be due it reads the review
again every second.

### The delegate's conversation

A delegated review never runs in the conversation the review's passes run in:
reviewer instructions would enter the author's context, and the author would
read the delegate's reasoning.
The converse holds too: a pass refuses to run in a delegate's conversation.
Each profile gets one conversation per review, created on its first run (`query`
with `new = true`, titled `Review R-1h4k2m9: <title> (rfd)`) and reused on later
runs, so the delegate knows what it proposed before.
A run's turn writes no files, so ending one records no new version.
`delegates` maps each profile to its conversation.

Every run sends the profile's `cfg`, after the plugin options a pass already
forwards (`assistant`, `max_chars`, `dir`).
On an existing conversation the host records only the difference as a config
delta, so an unchanged profile records nothing, and a setting a profile adds or
changes reaches the conversation on its next run.
A setting a profile removes stays in its conversation until negative config
deltas ([RFD 070]) can record the removal.

### The run's message

The first run in a delegate's conversation carries each file whole, with line
numbers, and every comment and thread the review holds, drafts and proposals
from other runs included, so the delegate doesn't repeat what is there:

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

A later run in the same conversation carries the diff since that conversation's
last run, then how the reviewer answered its proposals (waiting, endorsed,
referred, dismissed, shared, sent).
Every run carries every comment and its whole thread as it reads now, the
delegate's own proposals included with the reviewer's notes and the assistant's
replies: a thread changes in place, which a list of what is new since the last
run would miss.
That is how the delegate learns which of its findings the reviewer dismissed and
why, and what the reviewer and the assistant made of the rest.

A comment a delegated review proposed says so in its heading, in a pass's
message as in a delegated review's, with the reviewer's answer: `R-1h4k2m9#4 at
docs/a.md:42:5-42:31, by rfd's delegated review, endorsed by the reviewer`,
`referred by the reviewer for evaluation`, or `dismissed by the reviewer, who
asks for your view on the dismissal`.
In a pass's message the reviewer's note follows under `The reviewer's note`, so
the assistant reads who wrote the point and who stood behind it, as a commit's
author and committer read apart.
`review.toml` tells the assistant that the reviewer stands behind the problem an
endorsed comment names, not necessarily the fix it proposes, which the assistant
weighs as one option among its own; and that a shared dismissal asks only for
its view, `decline` when it agrees and `suggest` when it thinks the delegate had
a point, with no change to the files.

The instructions live in configuration, as a pass's do.
`jp review init DIR` writes `delegate.toml` beside `review.toml`: a system
prompt section saying the delegate reviews on the reviewer's behalf, proposes
with `review_propose`, edits no files, and ends with a short summary, and the
tool settings that enable the three tools below.
The section also tells the delegate that a persona's layout for a written review
(headings, numbered sections) gives way to one proposal per finding, while its
judgement of what to look for stands; when the persona sorts findings into
kinds, the kind opens the proposal's body.
A profile names it in its `cfg` beside a persona.

### Tools

**`review_propose`** writes a proposal:

| Parameter    | Type             | Meaning                                                                                   |
| ------------ | ---------------- | ----------------------------------------------------------------------------------------- |
| `review`     | string           | The review, `R-1h4k2m9`.                                                                  |
| `path`       | string, optional | Tracked file; targets the whole review when omitted.                                      |
| `lines`      | string, optional | Line or lines, `42` or `42-45`, in the version the run started with.                      |
| `quote`      | string, optional | Text occurring once in `lines`, to narrow the proposal to it.                             |
| `body`       | string           | Markdown.                                                                                 |
| `suggestion` | string, optional | Replacement text for the range, which makes the proposal a suggestion.                    |
| `comment`    | string, optional | Comment ID (`R-1h4k2m9#4`) to reply in; cannot be combined with a location or suggestion. |

It is accepted only from the conversation of the delegated review running on the
review, and holds bodies to `delegate.max_chars` (2000 by default), since a
finding with its reasoning runs longer than a reply.

**`review_show`** returns the review's comments and threads, its passes and
delegated reviews with their outcomes and closing messages, and its versions;
given `comment`, one thread in full.
Called from the conversation the passes run in, it returns only what passes
sent: no proposals waiting or dismissed, no unsent drafts or draft replies, and
no delegated reviews.
The author reads a delegate's comment when a pass sends it, and never one the
reviewer dismissed without sharing it.
The delegate's conversation, the CLI, and the browser read the review whole.

**`review_diff`** returns the unified diff between two versions, or across a
pass, for the review's files or one of them, as `jp review diff` prints it.

The two read tools are accepted from the review's conversation and from its
delegates' conversations, so the author's passes can use them too: `review.toml`
enables them beside the pass tools.
They are thin wrappers over `view` and `cmd::diff`.
The profile's persona adds whatever else the delegate reads with, such as the
file and git reading tools `personas/rfd-reviewer` enables.

`jp review tools init DIR` writes the three new definitions with the existing
three, each off unless a configuration turns it on.
`review_comment` is unchanged: it opens the assistant's comment, which a
proposal is not, and keeping the two apart lets configuration give each side
only its own tool.

### Configuration

```toml
[plugins.command.review.options.delegate]
# The profile `jp review delegate` and the browser pick when none is named.
default = "rfd"

# Maximum characters in a proposal's body. 2000 by default.
max_chars = 2000

[plugins.command.review.options.delegate.profiles.rfd]
label = "RFD review"
cfg = ["personas/rfd-reviewer", "review/delegate"]

[plugins.command.review.options.delegate.profiles.security]
label = "Security"
cfg = ["personas/security-reviewer", "review/delegate"]
```

```toml
[plugins.command.review.options.automate]
# Maximum number of rounds. Defaults to 10.
max_rounds = 10

# Delay in seconds before each run after the first. Defaults to 5.
delay_secs = 5

# Whether the assistant may escalate comments to the reviewer. Defaults to true.
escalate = true
```

The `automate` options supply defaults for both the browser composer and `jp
review automate`, which can override `max_rounds` and `escalate` per automated
review.
The profile defaults to `delegate.default`.

A profile's `cfg` sets the model as any configuration does.
`default` names a configured profile, and an unnamed delegated review runs under
it, or under the only profile when there is one.
The browser and the CLI name a profile, never configurations: a request to the
server choosing what a turn runs under would run whatever any caller reaching
the port asked for, the rule `api::pass_request` applies to passes.
With no profile configured, **Review with…** is not shown and `jp review
delegate` says how to add one.

### HTTP API

| Endpoint                                               | Description                                                                      |
| ------------------------------------------------------ | -------------------------------------------------------------------------------- |
| `POST /api/reviews/{id}/delegations`                   | Start a delegated review: `{ "profile": "rfd", "message": "…" }`, both optional. |
| `POST /api/reviews/{id}/automations`                   | Start an automated review: `profile`, `max_rounds`, `escalate`, `message`.       |
| `POST /api/reviews/{id}/stop`                          | Gains `delegation` and `automation`, beside `pass`, naming what to stop.         |
| `POST /api/reviews/{id}/comments/{n}/endorse`          | Endorse a proposal: `{ "note": "…" }`, optional.                                 |
| `POST /api/reviews/{id}/comments/{n}/refer`            | Refer a proposal: `{ "note": "…", "edit": true }`, both optional.                |
| `POST /api/reviews/{id}/comments/{n}/dismiss`          | Dismiss a proposal: `{ "note": "…", "share": true }`, both optional.             |
| `POST /api/reviews/{id}/proposals/endorse`, `/dismiss` | Endorse, or dismiss without sharing, the proposals the body lists, or every one. |
| `POST /api/reviews/{id}/proposals/refer`               | Refer the proposals the body lists, or every one, with `edit` as above.          |

`GET /api/reviews/{id}` reports a running delegated review the way it reports a
running pass (`running` gains `kind`), lists delegated reviews beside passes,
and gives each proposal its `proposal` record.
Every poll also lists the configured profiles by name and label, beside the
review rather than in it: a profile configured while a page is open reaches it
without the review changing.
`POST /api/reviews/{id}/comments/{n}/reopen` proposes a dismissed proposal
again.
The bulk endpoints take the same `note`, `share`, and `edit` as the single ones.

`POST /api/reviews/{id}/automations` returns once the automated review is
recorded, and the server drives it in the background.
All body fields are optional, and requests specify settings rather than raw
config overlays.
`POST /api/reviews/{id}/stop` returns the interrupted run and its `kind`, or,
when stopping a waiting automated review, returns the automated review once its
end record is written.
`GET /api/reviews/{id}` lists automated reviews under `automations` alongside
passes and delegated reviews.
Every poll also reports any active automated review under `automation` (with
`stoppable` and any scheduled `next` run carrying its assigned number and
countdown seconds), plus the server's `automate` defaults for the composer.

### Surfaces

Each operation is offered wherever its side of the review works: the reviewer's
in the CLI and the browser, the assistant's and the delegate's in their tools.
A cell left empty says why.

| Operation                                 | CLI                                | Browser                            | Tools                                   |
| ----------------------------------------- | ---------------------------------- | ---------------------------------- | --------------------------------------- |
| List profiles                             | `profiles`                         | the picker                         | none: only the reviewer starts a run    |
| Start a delegated review                  | `delegate`                         | **Review with…**                   | none: a tool call can't start a turn    |
| Stop one                                  | Ctrl-C where it runs               | **Stop**, where the server ran     | none: as passes                         |
| Propose, or reply in a thread             | none: the delegate's               | none: the delegate's               | `review_propose`                        |
| Endorse or dismiss, with a note, sharing  | `endorse`, `dismiss -m`, `--share` | card, composer                     | none: the reviewer's answer             |
| Refer, with a note, allowing edits        | `refer -m`, `--edit`               | card, composer                     | none: the reviewer's answer             |
| The same in bulk                          | `--all`                            | the row of **… all** buttons       | none: the reviewer's answer             |
| Reopen a dismissal                        | `reopen`                           | **Reopen**                         | none: the reviewer's answer             |
| Read delegated reviews and their messages | `show`                             | the panel                          | `review_show`, from the delegate's side |
| Start an automated review                 | `automate`                         | **Review with…** composer checkbox | none: tool calls cannot start turns     |
| Stop an automated review                  | Ctrl-C where it runs               | **Cancel**, **Stop**               | none: as passes                         |
| Read automated review status              | `show`                             | comments panel                     | none: reviewer-only                     |
| Diff automated review changes             | `diff --from N --to M`             | header view picker                 | `review_diff`, by version               |
| Escalate a comment to the reviewer        | none: assistant-only               | none: assistant-only               | `review_reply`, verdict `escalate`      |

The reasons fall in two kinds.
A tool call is a process of its own that the host closes after `init` ([RFD
136]), so no tool starts or stops a turn.
And the reviewer is the gate between a delegate's findings and the assistant
that acts on them, so no tool answers a proposal: an assistant endorsing what
its reviewer found would answer its own review.
Referring keeps the gate: the assistant suggests what it would change, and the
reviewer decides whether the change is made.
Referring with edits and automated reviews are explicit ways for the reviewer to
open that gate, either for named proposals or for the bounded, stoppable rounds
of an automated review.

## Drawbacks

- **Proposals block passes.** A reviewer who wants to send their own comments
  first has to answer every proposal.
  This is deliberate: a pass must not send text the reviewer hasn't read.
- **The delegate's wording stands.** A reviewer who would phrase a finding
  differently can't fix it in place; they add a note or write their own comment,
  and the assistant reads both.
- **The delegate's own reading tools see the working tree.** Its prompt and
  `review_propose` use the run's starting version, but a file tool reading a
  file the reviewer saved during the run sees the newer text.
- **`review.json` grows** by one record per delegated review and the history of
  every proposal.

## Alternatives

- **A pass with a side.** [T-1r5ydxf] proposed recording on each pass which side
  its turn writes for.
  Every consumer of passes would branch on it: which pass carries files or a
  diff, what a pass sends, which conversation binds the review, which pass
  recorded a version.
- **Plain drafts.** Writing findings straight as the reviewer's drafts is
  simpler, but an unread finding and a checked one would look the same, and the
  next pass would send both under the reviewer's name.
- **Keep and discard.** Proposals kept as the reviewer's own drafts, editable,
  or discarded and removed, came first.
  A kept proposal read as the reviewer's own to the assistant, which weighed a
  model's proposed fix as if the reviewer had chosen it; a discarded one left no
  record the assistant or the delegate could argue with; and an edit hid what
  the delegate had said.
  Endorsing and dismissing keeps each voice apart and on the record.
- **The delegate in the review's conversation.** Cheaper on tokens, since that
  conversation holds the files, but it mixes the two sides' instructions and
  lets the author read the reviewer's reasoning.
- **One delegate conversation for all profiles.** Profiles differ in persona and
  model, and a conversation pins its configuration, so each profile gets its
  own.
- **A role parameter on `review_comment`.** One tool for both sides cannot be
  given to one side alone, and a proposal takes a suggestion where the
  assistant's comment does not.
- **Configurations named in the request.** Rejected for the reason passes reject
  them; profiles give the same choice through configuration.

## Non-Goals

- **Delegates editing files.** A delegate proposes; the assistant edits during a
  pass.
- **Endorsing proposals automatically.** An automated review refers the
  proposals of each round, which tells the assistant that the reviewer has not
  read them.
- **Unbounded automated reviews.** Every automated review stops at `max_rounds`
  at the latest.
- **Running a pass and a delegated review at once.**
- **Migrating `just rfd-review` and `just pr-review`.** Moving the recipes onto
  delegated reviews is [T-1r5ydxf]'s work once this lands.

## Risks and Open Questions

- **Duplicate findings.** The delegate is told about every existing comment and
  its own dismissed proposals, but nothing stops it proposing the same point
  twice.
  If this is common, a later change can reject a proposal on a range a waiting
  proposal already covers.
- **Prompt size.** Every run carries every thread, and the first run the files
  too.
  Reviews with long histories may need threads summarized, with `review_show`
  for the detail.
- **Persona fit.** `personas/rfd-reviewer` asks for an answer under numbered
  headings.
  `delegate.toml` tells the delegate to keep a persona's judgement and drop its
  layout, which spares a variant of each persona; whether models follow that
  over the persona's own instructions is found out in the first live runs, and a
  persona variant is the fallback.

## Implementation Plan

### Phase 1: Engine and CLI

Add delegated reviews and proposals to the model and store, the `proposed` and
`dismissed` statuses, and the pass refusal; `jp review delegate`, `endorse`,
`refer`, and `dismiss`; `review_propose`, `review_show`, and `review_diff`; and
`delegate.toml` in `jp review init`.
After this phase the whole loop works from the terminal.
Mergeable on its own.

### Phase 2: Server

The endpoints above, `kind` on `running`, profiles in the review detail, and
stopping and shutting down delegated reviews the way passes are.
Depends on Phase 1.

### Phase 3: Browser UI

**Review with…** and its composer, the running state and the disabled buttons,
proposal highlights and cards with Endorse, Refer, and Dismiss and their note,
the bulk actions, and the reason **Send** is disabled.
Depends on Phase 2.

### Phase 4: Profiles for this workspace

An `rfd` profile with a reviewer persona that files findings as proposals, in
`.jp/config.toml`.
Then [T-1r5ydxf] rewrites `just rfd-review` on it.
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
