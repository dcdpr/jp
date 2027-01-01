# Send a branch as a diff instead of whole files

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=150
- **Label**: type=feature
- **Parent**: T-2ah7rfk

The first message a review sends in a conversation carries every tracked file in
full, with line numbers (`Carry::Files` in `src/pass.rs`).
That works for one document.
For a branch it sends every changed file in full, even to the conversation that
just wrote the code.

Depends on T-2ah828r.

## Proposal

For a review of a change set, the first message depends on whether the
conversation has already seen the changes:

| Conversation                                                   | First message                  |
| -------------------------------------------------------------- | ------------------------------ |
| New conversation (first delegate run, or a new pass)           | The diff against the base      |
| Existing conversation (bound at creation or named with `--id`) | The changed paths and comments |

Subsequent messages continue to send only what changed since the previous pass
or delegated review.
Explicit file-list reviews continue to send whole files.

- **Numbered diff.** Every line carries its line number, with removed lines
  numbered as in the base.
  The model copies the line number directly instead of computing it from hunk
  headers, eliminating the line-counting instructions needed in
  `skill/pr-review`.
- **Renamed files.** Show both the old and new paths, and include only the
  edited lines in the diff.
- **Comments on removed lines.** Extend `review_propose` and `review_comment` so
  they can anchor comments to base line numbers, not only lines in the current
  file.
- **Change log.** Include the output of the comparison `log` command when
  configured, so a delegate can check the diff against the stated intent.
  For a branch, this provides the commit messages (replacing the pull request
  description used by `skill/pr-review`).
- **Generated and binary files.** List generated and binary files by path only,
  without diff content.
- **Large diffs.** Above a size threshold, list the remaining files with their
  sizes so the model can inspect them on demand with `review_diff`.
  Set the threshold after measuring a few real branches.

## Tasks

- [ ] Render a numbered diff, with snapshot tests for added, changed, renamed,
      and deleted files
- [ ] Choose the first message by conversation, for passes and delegated reviews
- [ ] Allow `review_propose` and `review_comment` to target base lines
- [ ] Include the output of the `log` command
- [ ] Measure real branches and set the diff size threshold
- [ ] Update RFDs 136 and 150, and the instructions in `review.toml` and
      `delegate.toml`
