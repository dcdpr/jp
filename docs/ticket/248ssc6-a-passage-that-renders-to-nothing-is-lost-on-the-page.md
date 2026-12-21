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

A passage is text the page draws.
The UI reads the source ranges the rendered file draws text for from its
`data-s`/`data-e` spans (`mapping::drawn`), and `layout::passage` takes them
(`layout::Shown`):

- An outdated comment whose reply points at text that draws nothing falls back
  to the diff's successor lines, here the whole code block.

- A comment whose range still draws nothing has no passage: it is listed with
  the comments on the whole file, no inline thread opens for it, and a reply to
  it is written in the comments panel, where its picked card shows the whole
  thread.

- [x] Failing test: a passage over a fence line only (host tests in
      `layout_tests.rs`, over the drawn ranges of a code block)

- [x] The passage is highlighted, scrolled to, and the thread seated under it
