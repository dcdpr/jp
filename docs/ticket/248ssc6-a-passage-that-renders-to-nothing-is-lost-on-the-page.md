# A passage that renders to nothing is lost on the page

- **Status**: Todo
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

The passage should cover text the reader can see.
Options:

- In the UI, where the rendered spans are known, widen any passage that overlaps
  no spans to the enclosing block (the code block in this case).
- Take the union of the reply's change anchor and the comment's own successor
  lines, so a change at the edge of the commented text still covers it.

Either way, if a thread still cannot be anchored in the file, do not append it
to the end of the stage; omit the inline thread and keep the card selected in
the comments panel.

- [ ] Failing browser test: a passage over a fence line only
- [ ] The passage is highlighted, scrolled to, and the thread seated under it
