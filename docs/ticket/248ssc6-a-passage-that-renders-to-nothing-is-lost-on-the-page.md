# A passage that renders to nothing is lost on the page

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=140
- **Label**: type=bug

When a comment's passage covers only Markdown syntax that produces no rendered
text, the passage is not highlighted, selecting its card does not scroll to it,
and its inline thread is appended to the end of the file.

Seen in a review: a comment on a fenced code block's lines asked for a language
on the fence.
The pass changed only the fence line (` ``` ` to ` ```rs `) and reported that
line as its change.
The comment is outdated, so its passage is the reply's change anchor
(`layout::replacement` prefers `layout::reply_change`), which is the fence line.
`md-html` emits no span for a fence line, so:

- `highlight::ranges` finds no spans to paint, and `reveal` finds nothing to
  scroll to.
- `seat::under` finds no block, and `seat_under` appends the thread to the end
  of the stage.

## Fix

A passage must overlap rendered text.
The UI extracts rendered source ranges from the HTML `data-s`/`data-e` spans
(`mapping::drawn`) and passes them to `layout::passage` via `layout::Shown`:

- An outdated comment whose reply points at non-rendering syntax falls back to
  the diff successor lines (here, the whole code block).

- A comment whose range still overlaps no rendered text has no passage: it is
  listed with file-level comments, opens no inline thread, and opens its reply
  composer in the comments panel where the selected card shows the full thread.

- [x] Failing test: a passage over a fence line only (host tests in
      `layout_tests.rs`, over the drawn ranges of a code block)

- [x] The passage is highlighted, scrolled to, and the thread seated under it
