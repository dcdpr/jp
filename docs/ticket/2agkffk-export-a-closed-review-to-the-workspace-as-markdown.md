# Export a closed review to the workspace as Markdown

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: type=feature

A finished review is only readable through `jp review`, from user-local storage
on one machine.
Review threads on a GitHub pull request stay readable for everyone, and
`jp-review` is replacing them.

Exporting a review writes it into the workspace as a Markdown file that can be
committed with the branch.
Other contributors can read it, and a later assistant can learn from mistakes
made by earlier assistants and how they were corrected.

## Decided

- **Opt-in export.** The reviewer either closes a review or exports and closes
  it.
  The CLI and the browser offer both.
  The browser has no close action yet, only the endpoint (`POST
  /api/reviews/{id}/close`).
- **The export is a copy.** The live review stays in the store, and `jp review`
  never reads the file back.
- **Written to the review checkout.** The exported file is written into the
  checkout that owns the review (T-1sndsgh).
- **Self-contained output.** The file stands on its own without the review
  store.
  For each comment, it includes the file path and line range, the quoted text,
  the author (reviewer, assistant, or delegate profile), the verdicts, and the
  replies, grouped so the passes can be read in order.
  Dismissed proposals and their dismissal reasons are included, because they
  show why a proposal was rejected.
- **No machine-local identifiers.** The export contains no absolute paths and no
  root keys.
- **Metadata header.** The file starts with a metadata header, like tickets and
  wiki pages, so scripts can parse it and assistants can search it.

The action is called "close" because reviews already have that state.
"Archive" is a state of conversations.

## Open questions

- Which directory exports go in, and the option that sets it.
- How much of the diff for each pass to include beside the quoted text.
- Whether to list the conversation IDs where passes ran, since other
  contributors may not have those conversations.
- Whether re-exporting a reopened review overwrites the existing file or returns
  an error.
- Whether a previously exported Markdown file should be excluded from later
  change-set reviews.

## Tasks

- [ ] Resolve the open questions and document the export format here
- [ ] Render a review as Markdown, with a snapshot test covering several passes,
      a delegated review, and a dismissed proposal
- [ ] Export and close from the CLI
- [ ] Add close and export-and-close actions in the browser
- [ ] Document Markdown export in RFD 136

How assistants find and use the exports is follow-up work.
