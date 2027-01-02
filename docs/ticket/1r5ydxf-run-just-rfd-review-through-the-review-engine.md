# Run `just rfd-review` through the review engine

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-24
- **Label**: domain=plugins
- **Label**: domain=tooling
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: type=feature

`just rfd-review NNN` runs one `jp query` under `personas/rfd-reviewer` and gets
back one long answer, sorted into four buckets.
`just rfd-triage NNN` attaches that answer to a second conversation, under
`personas/rfd-triager`, which gives each point a verdict.
Neither is tied to the text: a finding names its section in prose, and the
author reads two transcripts beside the RFD.

The review engine ([RFD 136]) and its browser UI ([RFD 140]) hold the same
exchange as comments on ranges of the file, each with a thread and a verdict.
This ticket moves the RFD review onto them:

1. The reviewing model files each finding as a comment on the lines it concerns.
2. The author reads them in the browser, and edits or withdraws the ones that
   are wrong.
3. Send delivers what is left to the authoring assistant, whose verdicts
   (accept, amend, decline, defer, ask) take the place of the triage step.

## What the engine lacks

- **A pass that writes for the reviewer.** Every pass is sent to the assistant,
  and what its turn writes is the assistant's: `review_comment` stores an open
  comment with `Role::Assistant` (`src/tool.rs`), which the author can answer
  and resolve, but not edit or withdraw.
  A reviewing model's findings have to land as the reviewer's drafts, which can
  be edited, withdrawn, and sent with the next pass.
  A pass has to record which side its turn writes for, and the tools have to
  read it.
- **What such a pass sends.** `Review::submit` sends every comment that waits on
  the assistant, and the drafts among them stop being drafts (`src/pass.rs`).
  A comment's part of the message is what the reviewer wrote since the assistant
  last did (`Comment::unanswered`).
  A reviewer's pass has to leave the author's drafts as they are, and from its
  second round on it is sent the threads the assistant answered, which is what
  the attached triage turn carries in the recipes.
- **A conversation per side.** A review runs every pass in one conversation:
  `Passes::conversation_for` refuses a pass that names another
  (`Refusal::Bound`).
  The reviewing model and the authoring assistant need one each, so that neither
  reads the other's reasoning, and each keeps its own model and persona.
- **A configuration per side.** `jp review submit --cfg` adds configurations to
  one pass, which is enough for a recipe.
  A pass started in the browser runs under `plugins.command.review.options.cfg`
  alone (`api::pass_request`), so the browser can only send to the author unless
  the options name a reviewer's configuration too.
- **Length.** What the tools write is capped at `max_chars`, 600 characters
  unless configured.
  A finding with its explanation and a proposed fix is longer.

## The persona

`personas/rfd-reviewer` asks for an answer under numbered headings.
A variant of it asks for one `review_comment` per finding, on the lines the
finding concerns, naming its bucket (architecture, interface, code shape,
other), and for a short closing summary.
`config/review.toml`, which tells an assistant to change the files, must not
apply to it: the reviewer reads and comments.

## The recipes

`just rfd-review NNN` becomes:

1. Find the open review titled `rfd-review:NNN`, or start one of the RFD's file
   (`jp review start`).
2. Run a reviewer's pass on it, with the review prompt as its message.
3. Open it in the browser (`jp review open`).

`just rfd-triage` is removed: sending the review to the authoring assistant is
the Send button, or `jp review submit`.
The Bear note lookups of both recipes are removed with them.
`_bear-note` itself stays, for `rfd/<id>/implement`.

## Steps

- [ ] Let a pass write for the reviewer: the pass records its side,
      `review_comment` under it stores a reviewer's draft, and `review.json` and
      RFD 136 describe it.
- [ ] Keep a reviewer's pass from sending the drafts that wait on the assistant,
      and send it the threads the assistant answered.
- [ ] Bind a review to one conversation per side.
- [ ] Let a reviewer's pass name its configuration, from `jp review submit` and
      from the browser.
- [ ] Let a reviewer's findings run longer than `max_chars` allows a reply.
- [ ] Add the persona that files its findings as comments.
- [ ] Rewrite `just rfd-review` on `jp review`, and remove `just rfd-triage`.

## Comments

-----

- **From**: jp
- **Date**: 2027-01-01T23:18:57Z

Delegated reviews ([RFD 150]) and automated reviews (T-2cce28n) were built after
this ticket was filed.
Between them, six of the seven steps are covered in another shape, leaving only
the recipes.

## Capabilities already implemented

| Step in this ticket                                                        | What covers it                                                                                                                                                                      |
| -------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A pass that writes for the reviewer                                        | A delegated review. The model files findings with `review_propose`, as proposals.                                                                                                   |
| Keep it from sending the author's drafts, and send it the answered threads | A delegated review sends nothing to the assistant, and each run includes all current threads.                                                                                       |
| A conversation per side                                                    | The delegate runs in a conversation of its own (`Refusal::Delegate`).                                                                                                               |
| A configuration per side                                                   | Profiles under `plugins.command.review.options.delegate.profiles`, from the CLI and the browser. This workspace has `rfd`, which is `personas/rfd-reviewer` plus `review/delegate`. |
| Longer findings                                                            | `delegate.max_chars`, 2000 by default.                                                                                                                                              |
| A persona that files findings as comments                                  | `delegate.toml` tells the delegate to keep a persona's judgement and drop its layout, so `personas/rfd-reviewer` is used as it is.                                                  |

One difference from the description: a proposal is not a reviewer draft.
The author cannot edit or withdraw a proposal; instead, the author endorses,
refers, or dismisses it with an optional note.

## What is left

Only the last step remains: rewrite `just rfd-review` on `jp review`, and remove
`just rfd-triage` along with the Bear note lookups.
The recipe becomes:

1. Find the open review titled `rfd-review:NNN` (`jp -F json review ls`), or
   start one (`jp review start FILE --title rfd-review:NNN`).
2. Run `jp review delegate ID --profile rfd -m PROMPT`.
3. Open it (`jp review open ID`).

Triage then consists of the author answering the proposals and clicking
**Send**.

## Automated reviews as the unattended variant

`jp review automate ID --profile rfd --max-rounds N` runs the delegated review,
refers its proposals to the assistant unread with edits allowed, sends the pass,
and repeats until a stop rule ends it.
The assistant's verdicts replace the manual triage step between rounds.
Details a recipe must handle:

- **Unreviewed edits.** Automated reviews edit the RFD for findings the reviewer
  has not read, so the recipe should make automation opt-in (for example, `just
  rfd-review NNN` for a delegated review and a flag for automation).
- **Pending proposals are included.** `jp review automate` is refused while a
  pass or delegated review is running, but accepts pending proposals and refers
  them alongside round 1.
  Any proposals it referred that were not sent in a pass revert to pending
  proposals when the automated review ends.
- **Exit codes.** `jp review automate` exits non-zero only when a run fails or
  the driving process loses its host.
  Ending as `escalated`, `max_rounds`, `declined_twice`, `taken_over`, or
  `cancelled` exits 0.
  Use `jp -F json review automate` to inspect `ended.reason` in scripts.
- **Diff command output.** When finished, it prints `jp review diff ID --from N
  --to M` so the author can inspect all changes.

## One live run

On a scratch review of a small RFD-shaped file with two planted contradictions,
under the `rfd` profile:

- The delegate filed two proposals, each opening with its bucket (`INTERFACE:`),
  so the persona's classification survived `delegate.toml` without a persona
  variant.
  Because this was one run on one small file, it does not settle RFD 150's open
  question on persona fit.
- The assistant edited the file and replied `accept` and `amend`, the second
  delegated review proposed nothing, and the automated review ended as
  `nothing_proposed` after two rounds.

Manual terminal testing of `jp review automate` (including Ctrl-C handling) is
still pending; coverage so far is host tests only.

## Scope

RFD 150 lists moving both `just rfd-review` and `just pr-review` as this
ticket's work, while this ticket covers only the RFD recipes.
The PR recipes are tracked in T-2ah837b.

[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
[RFD 140]: ../rfd/140-browser-frontend-for-the-review-engine.md
[RFD 150]: ../rfd/150-delegated-review.md
