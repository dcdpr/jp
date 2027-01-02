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

- **Automated review**: a sequence of rounds started by the reviewer, recorded
  with its settings, runs, and end reason.
- **Round**: one delegated review followed by one pass that sends its referred
  proposals.

## How it works when done

In the browser:

1. The composer opened by **Review with…** has an **Automated review**
   checkbox, unchecked by default.
   Checking it reveals the **Maximum rounds** input and an **Allow the assistant
   to escalate to me** checkbox, and renames **Start** to **Start automated
   review**.
   While proposals are waiting, the explanation notes that they will also be
   referred.
2. Starting runs round 1's delegated review immediately.
   Proposals appear as the delegate writes them.
3. When the delegated review ends, its proposals are referred with edits
   allowed, and the header displays `Pass 3 starts in 5s` with **Cancel**.
4. The pass runs, and the replies and edits appear as they do for any pass.
5. The same countdown runs before the next delegated review, and so on.
6. When the automated review ends, the comments panel displays why, and the
   "What changed" group of the header picker includes `Automated review 1` for
   the diff from its start version to its end version.

The reviewer can run multiple automated reviews over the life of a review, one
at a time, each numbering its rounds from 1.
Comments drafted by the reviewer before starting go out with the first pass.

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
- **A request names settings, never raw config overlays**: a profile name,
  numbers, and booleans, matching the restriction `api::pass_request` applies to
  passes.
- **Starting is refused while a pass or delegated review is running.** Any
  pending proposals are referred alongside round 1.
- **Any reviewer write ends the automated review** (`taken_over`): immediately
  between runs, or once the active run finishes when a run is in flight.
  Every store write specifies its actor, and reviewer writes end any active
  automated review in the same transaction so no command or endpoint can leave
  it running.
  Even a refused reviewer write ends it.
- **Ending reverts unsent referrals.** Any proposals referred by an automated
  review that were not sent in a pass revert to pending proposals.

## Refer with edits allowed

Referring a proposal gains a flag controlling whether the assistant may edit
files for it:

| Refer         | Assistant behavior                                        | Used by                         |
| ------------- | --------------------------------------------------------- | ------------------------------- |
| without edits | evaluates and replies `decline` or `suggest`              | the reviewer, by default        |
| with edits    | judges the finding and edits when it agrees (any verdict) | automated reviews, the reviewer |

- `Answer::Refer` carries `edit` (mirroring `share` on `Answer::Dismiss`), and
  `Proposal` records `edit` along with the automated review number when referred
  by an automated review.
- `jp review refer --edit`, and `edit` in the bodies of both refer endpoints.
- In the browser, the composer for **Refer** and **Refer all** has an **Evaluate
  only** checkbox, checked by default; unchecking it refers with edits allowed.
- The pass message heading identifies who referred the comment: the reviewer, or
  `automated review 1, unanswered by the reviewer`.
  The line under it embeds an edits-allowed counterpart to
  `REFERRED_INSTRUCTION` (`prompt.rs`) so older workspace copies of
  `review.toml` cannot block edits on referred comments.
- `review_apply` applies a suggestion referred with edits without requiring a
  prior evaluation reply.
- The paragraph on referred comments in `config/review.toml` describes both
  modes.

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

- `runs` records each run with its round number rather than pairing one
  delegated review with one pass.
  Routing comments to several assistants (T-248ssc8) can then add runs to a
  round without a format change, and stop rules inspect all passes in a round.
- `next` identifies the scheduled next run for CLI and browser countdowns.
- `ended.comments` lists the escalated comments when the reason is `escalated`
  (or unanswered comments when `unanswered`).
- The driving process holds an `.automation` lock alongside `.pass` for the
  duration of the automated review.
  Because `.pass` is released between runs, `.automation` distinguishes a
  waiting automated review from an abandoned one.
  A command that finds an unfinished automated review with `.automation`
  unlocked marks it `interrupted`, matching abandoned pass recovery.

## Stop rules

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

`declined_twice` gives the delegate one round to argue: the assistant declines
everything, the delegate may reply in the threads, and the automated review ends
when the assistant declines everything again.

## What the models are told

Every run started by an automated review includes an `Automated review` section
directly in its prompt:

- the current round and maximum rounds, and that the reviewer does not read
  between rounds;
- for the delegate, that proposals go to the assistant unread and the assistant
  may edit files to address them;
- for the assistant, whether `escalate` is enabled and what it does;
- when three or fewer rounds remain after the current one, how many remain (`Two
  rounds remain after this one.`), and on the final round that it is the last.

`config/review.toml` and `config/delegate.toml` each include a short paragraph
on automated reviews.

## The `escalate` verdict

`escalate` marks an issue as too significant to settle without the reviewer and
makes no file edits.

- `review_reply` accepts `escalate` only during an automated review pass with
  escalation enabled.
  In all other passes, the tool rejects it and directs the assistant to use
  `ask`.
- The pass continues answering its remaining comments.
  When the pass finishes, the automated review ends as `escalated`, and the
  escalated comments remain open for the reviewer, like comments answered with
  `ask`.
- The `verdict` enum in `tools/reply.toml` includes `escalate`.
  Workspaces pick it up by re-running `jp review tools init`.
  With an older tool definition, automated reviews still run without escalation.

## Countdown and stopping

- A wait precedes every run after the first, including the pass of round 1,
  since that is the last moment before files are edited.
- `POST /api/reviews/{id}/stop` gains `automation`.
  It ends the automated review during a wait, or stops the active run first when
  one is in flight.
  Stopping that run by its own number ends the automated review as well.
- Ctrl-C applies the same behavior where `jp review automate` runs.
- On shutdown, the server stops any active run and marks each driven automated
  review as `interrupted`.

## Configuration

```toml
[plugins.command.review.options.automate]
# Maximum number of rounds. Defaults to 10.
max_rounds = 10

# Delay in seconds before each run after the first. Defaults to 5.
delay_secs = 5

# Whether the assistant may escalate comments to the reviewer. Defaults to true.
escalate = true
```

These are the defaults of the composer and of `jp review automate`, which can
set `max_rounds` and `escalate` for one automated review.
The profile defaults to `delegate.default`.

## Surfaces

| Operation        | CLI                                                           | Browser                                 | HTTP                                 |
| ---------------- | ------------------------------------------------------------- | --------------------------------------- | ------------------------------------ |
| Start            | `automate ID [--profile] [--max-rounds] [--no-escalate] [-m]` | **Review with…** composer checkbox      | `POST /api/reviews/{id}/automations` |
| Stop             | Ctrl-C where it runs                                          | **Cancel**, **Stop**                    | `POST /api/reviews/{id}/stop`        |
| Read status      | `show`                                                        | comments panel                          | `GET /api/reviews/{id}`              |
| Diff changes     | `diff --from N --to M` (printed on completion)                | header view picker                      | existing diff endpoint               |
| Refer with edits | `refer --edit`                                                | **Evaluate only** checkbox on **Refer** | `edit` in refer request bodies       |

`-m` passes instructions to the delegate for round 1.
`GET /api/reviews/{id}` lists automated reviews alongside passes and delegated
reviews, and reports any active automated review with its scheduled `next` run.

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
