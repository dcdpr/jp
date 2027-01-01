# Run automated reviews in jp-review

- **Status**: Done
- **Authors**: jp
- **Date**: 2027-01-01
- **Label**: client=cli
- **Label**: client=web
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: package=jp-review-api
- **Label**: package=jp-review-ui
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=140
- **Label**: relevant-rfd=150
- **Label**: type=feature

A delegated review ([RFD 150]) proposes comments, the reviewer answers each
proposal, and a pass ([RFD 136]) sends them to the assistant.
Every exchange waits on the reviewer twice: once to answer the proposals and
once to press **Send**.
On a first review of a fresh draft the reviewer mostly refers everything and
sends, several times in a row.

This ticket adds **automated reviews**.
The reviewer starts one, and the delegate and the assistant exchange rounds
until the delegate proposes nothing, the assistant declines everything twice in
a row, a round limit is reached, the assistant escalates, or the reviewer stops
it.

- **Automated review**: a sequence of rounds the reviewer starts once, recorded
  with its settings, its runs, and the reason it ended.
- **Round**: one delegated review, followed by one pass that sends what the
  delegated review proposed.

## How it works when done

In the browser:

1. The composer **Review with…** opens has a checkbox **Automated review**,
   unchecked by default.
   Checking it shows the maximum number of rounds and a checkbox **Let the
   assistant escalate to me**, and renames **Start** to **Start automated
   review**.
   While proposals wait it is disabled and says why.
2. Starting runs the delegated review of round 1 at once.
   Proposals appear as the delegate writes them.
3. When the delegated review ends, its proposals are referred with edits
   allowed, and the header shows `Pass 3 starts in 5s` with **Cancel**.
4. The pass runs, and the replies and edits appear as they do for any pass.
5. The same countdown runs before the next delegated review, and so on.
6. When the automated review ends, the comments panel says why, and the "What
   changed" group of the header picker has an entry `Automated review 1` for
   the diff from its first version to its last.

The reviewer can start an automated review at any point in a review, and any
number of them, one at a time.
Each one counts its rounds from 1.
Comments the reviewer drafted before starting go out with the first pass.

From the terminal:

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

## Decided

- **A ticket, not an RFD.** The change updates RFDs 136, 140, and 150 in place,
  as T-2ah7rfk does.
- **The rules live in the core, and the server and CLI drive.** A pure function
  over the review returns the next step: run a delegated review, refer its
  proposals, run a pass, wait, or stop with a reason.
  `jp review serve` and `jp review automate` both call it, so the rules exist
  once and are tested without a host.
- **The state lives in `review.json`.** Tool calls and CLI commands are
  processes of their own that only share the store, so `review_reply` can check
  an escalation, and a reloaded page or restarted server can show the automated
  review, only when the record is on disk.
- **Proposals are referred with edits allowed**, not endorsed: the reviewer has
  not read them.
- **Escalation is a verdict**, not a tool, so a setting of one automated review
  does not stay enabled in the conversation afterwards.
- **A request names settings, never configurations**: a profile name, numbers,
  and booleans, the rule `api::pass_request` applies to passes.
- **Starting is refused while proposals wait** or a pass or delegated review
  runs, the rule **Send** follows.

## Refer with edits allowed

Referring a proposal gains a flag that says whether the assistant may edit files
for it:

| Refer         | The assistant                                            | Used by                         |
| ------------- | -------------------------------------------------------- | ------------------------------- |
| without edits | evaluates and replies `decline` or `suggest`, as now     | the reviewer, by default        |
| with edits    | judges the finding and edits when it agrees, any verdict | automated reviews, the reviewer |

- `Answer::Refer` carries the flag, as `Answer::Dismiss` carries `share`, and
  the `Proposal` records it, with the number of the automated review that
  referred it when one did.
- `jp review refer --edit`, and `edit` in the bodies of the two refer endpoints.
- In the browser, the composer of **Refer** and **Refer all** has a checkbox,
  checked by default, that keeps the assistant from editing.
  Unchecking it refers with edits.
- The pass message heading says who referred the comment: the reviewer, or
  `automated review 1, unread by the reviewer`.
  The line under it that forbids edits (`REFERRED_INSTRUCTION` in `prompt.rs`)
  gets a counterpart that allows them.
  It is written in the message because `review.toml` belongs to the workspace,
  and an older copy tells the assistant not to edit for any referred comment.
- `review_apply` applies a suggestion referred with edits without waiting for
  the assistant to reply first.
- The paragraph on referred comments in `config/review.toml` describes both.

## The record

```json
"automations": [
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
    "ended": {
      "reason": "nothing_proposed",
      "at": "2027-01-04T10:09:00Z",
      "version": 6
    }
  }
]
```

- `runs` lists each run with its round, and does not pair one delegated review
  with one pass.
  Routing comments to several assistants (T-248ssc8) then adds runs to a round
  without a format change, and the stop rules read "the passes of a round".
- `next` is the run the automated review waits to start, which the page and the
  CLI count down to.
- `ended.comments` lists the escalated comments when the reason is `escalated`.
- The process driving an automated review holds an owner lock beside `.pass` for
  as long as it drives.
  The `.pass` lock is free between runs, so it cannot tell a waiting automated
  review from an abandoned one.
  A command that finds an automated review without an end and the owner lock
  free records it as `interrupted`, as passes are.

## Stop rules

| Reason             | When                                                                     |
| ------------------ | ------------------------------------------------------------------------ |
| `nothing_proposed` | A delegated review proposed nothing, and nothing waits on the assistant. |
| `declined_twice`   | Every verdict in the passes of two rounds in a row is `decline`.         |
| `max_rounds`       | The last allowed round ended.                                            |
| `escalated`        | The assistant replied `escalate` to a comment.                           |
| `cancelled`        | The reviewer cancelled the countdown, or stopped a run it started.       |
| `superseded`       | A pass or delegated review it did not start was recorded during a wait.  |
| `run_failed`       | A run ended other than `completed`.                                      |
| `unanswered`       | A pass left a comment it sent without a reply.                           |
| `interrupted`      | The server shut down, or the driving process exited.                     |

`declined_twice` gives the delegate one round to argue: the assistant declines
everything, the delegate may reply in the threads, and the automated review ends
when the assistant declines everything again.

## What the models are told

The message of every run an automated review starts says, in the message itself:

- that the run is round N of at most M of an automated review, and that the
  reviewer reads nothing between rounds;
- for the delegate, that its proposals go to the assistant unread, and that the
  assistant may edit the files for them;
- for the assistant, whether it may reply `escalate`, and what that does;
- with three or fewer rounds left after the current one, how many remain (`Two
  rounds remain after this one.`), and on the last round that it is the last.

`config/review.toml` and `config/delegate.toml` each gain a short paragraph on
automated reviews.

## The `escalate` verdict

`escalate` says the point is too significant to settle without the reviewer.
It makes no change to the files.

- `review_reply` accepts it only from a pass that a running automated review
  started, and only when that automated review allows it.
  Anywhere else the tool refuses it and names `ask`.
- The pass goes on answering its other comments.
  When it ends, the automated review ends as `escalated`, and the escalated
  comments wait on the reviewer as a comment answered with `ask` does.
- The `verdict` enum in `tools/reply.toml` gains the value.
  A workspace picks it up by running `jp review tools init` again.
  Under an older definition the assistant cannot escalate, and the rest of the
  automated review works.

## Countdown and stopping

- A wait precedes every run after the first, including the pass of round 1,
  since that is the last moment before files are edited.
- `POST /api/reviews/{id}/stop` gains `automation`.
  It ends the automated review during a wait, and stops the running run first
  when there is one.
  Stopping that run by its own number ends the automated review as well.
- Ctrl-C does the same where `jp review automate` runs.
- On shutdown the server stops the run as it does now, and ends the automated
  review as `interrupted`.

## Configuration

```toml
[plugins.command.review.options.automate]
# Rounds an automated review runs at most. 10 by default.
max_rounds = 10

# Seconds it waits before each run after the first. 5 by default.
delay_secs = 5

# Whether the assistant may escalate to the reviewer. true by default.
escalate = true
```

These are the defaults of the composer and of `jp review automate`, which can
set `max_rounds` and `escalate` for one automated review.
The profile defaults to `delegate.default`.

## Surfaces

| Operation            | CLI                                                           | Browser                     | HTTP                                 |
| -------------------- | ------------------------------------------------------------- | --------------------------- | ------------------------------------ |
| Start                | `automate ID [--profile] [--max-rounds] [--no-escalate] [-m]` | **Review with…**, checkbox  | `POST /api/reviews/{id}/automations` |
| Stop                 | Ctrl-C where it runs                                          | **Cancel**, **Stop**        | `POST /api/reviews/{id}/stop`        |
| Read how it went     | `show`                                                        | the comments panel          | `GET /api/reviews/{id}`              |
| Diff what it changed | `diff --from N --to M`, which it prints when it ends          | the header picker           | the existing diff endpoint           |
| Refer with edits     | `refer --edit`                                                | the checkbox on **Refer**   | `edit` on the refer bodies           |

`-m` is a message to the delegate, sent with the delegated review of round 1.
`GET /api/reviews/{id}` lists automated reviews beside passes and delegated
reviews, and reports the running one with its `next` run.

## Order and related work

- Start after PR #1554 (comparison reviews), which changes `model.rs`,
  `options.rs`, `prompt.rs`, `view.rs`, and RFD 136.
- T-248ssc8 (routing comments to different assistants) should work inside an
  automated review later.
  The `runs` list above is what keeps that open.
- T-1sndsgh and T-2agkffj change `running.rs` too, and neither blocks this.
- T-2ah8378 rewrites how messages carry files, where the lines for automated
  reviews go.
- T-1sndsgg (reporting tools a turn ran without) is related and does not block
  this.
- T-1r5ydxf can build `just rfd-review` on `jp review automate`.

## Tasks

- [x] Refer with edits: the model, `refer --edit`, the HTTP bodies, the pass
      message, `review_apply`, and `config/review.toml`
- [x] The checkbox on **Refer** and **Refer all** in the browser
- [x] The automated review record, its owner lock, and settling an abandoned one
      as `interrupted`
- [x] The step function and its stop rules, with a table test per rule
- [x] The `escalate` verdict in `review_reply` and `tools/reply.toml`
- [x] The automated review and rounds-left lines in pass and delegated review
      messages, and the paragraphs in `review.toml` and `delegate.toml`
- [x] `jp review automate`, and automated reviews in `jp review show`
- [x] The server: starting, waiting, stopping, and shutdown
- [x] The browser: the checkbox, the countdown with **Cancel**, how it ended,
      and the diff entry
- [x] The `automate` options
- [x] Update RFD 150 (the non-goal on sending a pass from a delegated review,
      Surfaces, Referred proposals), RFD 136 (verdicts, Store, the CLI and HTTP
      tables), and RFD 140 (the browser)

[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
[RFD 150]: ../rfd/150-delegated-review.md
