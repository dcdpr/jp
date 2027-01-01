# Start a branch review from the CLI, browser, or a tool

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: type=feature
- **Parent**: T-2ah7rfk

Asking an assistant to "start a review of this branch" should be enough.
Currently, `review_start`, `jp review start`, and the browser form accept only a
list of files.

Depends on T-2ah828r, which adds workspace-configured comparisons.

## Proposal

```sh
jp review start --compare                           # the default comparison
jp review start --compare uncommitted               # a named comparison
jp review start --compare branch --arg base=develop # with another base
```

- **`review_start`.** Accept `compare` and `args`, or `files`.
  When none of these arguments are provided, use the default comparison.
  The review is bound to the calling conversation.
- **Discovery and validation.** Reject an unknown comparison name with a list of
  configured comparison names, labels, and arguments so an assistant can
  self-correct.
  Instruct the assistant in the `review_start` tool description to omit all
  parameters when asked to review "this branch".
- **One review per comparison.** When the checkout already has an open review
  for the same comparison and arguments, the CLI, browser, and `review_start`
  return the existing review and note that it was reused.
  A branch keeps one review across review cycles unless the user explicitly asks
  to start a new one.
- **Title.** Default to the comparison label and checkout directory name unless
  a title is provided.
- **Access policy.** `review_start` checks read access per file.
  Any file in the change set denied by the policy is omitted, and the tool
  response lists the omitted paths.
- **Actionable errors.** Report clearly when no comparison is configured, when a
  comparison command fails (including its output), or when the change set is
  empty.
- **Browser form.** Offer configured comparisons alongside the file-list input,
  with form fields for each comparison argument.

## Tasks

- [ ] Support `--compare [NAME]` and `--arg KEY=VALUE` in `jp review start`
- [ ] Add `compare` and `args` parameters to `review_start`
- [ ] Support starting comparison reviews from the browser form
- [ ] Return the existing open review when one matches the comparison and
      arguments
- [ ] Update RFD 136
