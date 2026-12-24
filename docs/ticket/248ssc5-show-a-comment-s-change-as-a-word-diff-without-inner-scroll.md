# Show a comment's change as a word diff without inner scroll

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=140
- **Label**: type=enhancement

The diff under an outdated comment ("Changed in pass N; last seen in version M")
is hard to read:

- It is capped at `max-h-48` with its own scrollbar (`card::outdated`), inside a
  scrolling page.
  Scrolling past the bottom of the diff container scrolls the outer page.
- It highlights whole lines only.
  A reworded sentence appears as a removed line and an added line without
  indicating which words changed.
  Tools like `git diff --word-diff` tint the line and highlight the changed
  words.
- It displays raw Markdown, while the file above it is rendered.

To decide:

- Remove the height cap and collapse long diffs behind a "Show all N lines"
  toggle.
- Highlight changed words within modified line pairs on top of the line tint.
  The `similar` crate, which the server already uses for diffing, supports
  inline word diffs.
- Decide whether to render the diff as Markdown.
  A rendered diff reads like the file but hides Markdown-only changes (such as a
  code fence's language or link targets); the changes view (T-248ssc3) already
  shows the rendered result, so the card may be the right place for raw source.
