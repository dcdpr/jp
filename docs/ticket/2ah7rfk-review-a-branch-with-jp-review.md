# Review a branch with jp-review

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=140
- **Label**: relevant-rfd=150
- **Label**: type=tracking

Currently, reviewing a branch goes through a GitHub pull request.
`just pr-review` writes comments on the pull request, and `just pr-triage` reads
them back in the conversation that wrote the code.
`jp-review` already has the comments, verdicts, passes, and delegated reviews
needed for branch reviews, but it reviews a fixed list of files, and its browser
UI was built for Markdown documents.

The goal is to ask an assistant to start a review of the branch and complete the
entire review in `jp-review`.
Pull requests stay for CI and merging.

## How it works when done

1. In the conversation that wrote the code, ask for a review of the branch.
   `review_start` creates the review, bound to that conversation.
2. Running **Review with** using the `code` profile starts a delegated review,
   and the delegate model proposes comments.
3. The reviewer reads the diff in the browser, answers the proposals, and adds
   comments.
4. **Send** runs a pass in the bound conversation, where the assistant edits the
   files and replies with verdicts.
5. Repeat from step 2, in the same review, until no unresolved comments remain.
6. Commit, and optionally export the review (T-2agkffk).

Reviewing uncommitted work uses the same flow with another comparison, which
also covers reviewing a prose pass before committing it.

## Decided

- **Comparison-based reviews.** A review can target a configured comparison
  between an earlier workspace state and the working tree.
  The tracked file list updates automatically as the diff changes.
- **VCS-agnostic engine.** Comparisons sit behind a single interface.
  The first implementation runs a configured command that outputs a diff, and
  built-in git or jj support can be added behind the same interface later
  (T-2ah828r).
- **Markdown files keep the document view.** Other files get a code view.
- **Commit, push, pull requests, and merging stay out of `jp-review`.**
- **No new RFD.** The tickets that change behavior update RFDs 136, 140, and
  150.

## Order

The comparison engine (T-2ah828r) comes first.
Starting a branch review (T-2ah828s), diff-based messages (T-2ah8378), and the
UI tickets (T-2ah8379, T-2ah837a) build on it and can proceed in parallel.
The `code` profile (T-2ah837b) comes last, because retiring the PR recipes
depends on the rest.

## Related

- T-2agtq0f, T-1sndsgh, and T-2agkffj let one server handle the reviews of every
  worktree.
  They can proceed in parallel with this work, and both tracks change where
  reviews are created and files are recorded.
- T-2agkffk exports a review as Markdown and is not required to finish this
  tracking ticket.
- T-2aj3p8g highlights whole files in `md-html` for the source explorer, which
  the code view (T-2ah8379) needs too.
- T-248ssc3 lets the reviewer comment in the changes view of Markdown files.
