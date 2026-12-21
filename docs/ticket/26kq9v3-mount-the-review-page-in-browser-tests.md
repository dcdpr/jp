# Mount the review page in browser tests

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: client=web
- **Label**: package=jp-review-ui
- **Label**: type=task

The review UI's browser tests (`crates/plugins/command/review/ui/tests/`) reach
only the crate's public modules: `seat`, `highlight`, and `mapping`, tested
against hand-built HTML.
Nothing mounts the review page itself, so how its effects interact is untested:
the order of the animation frames they queue, which element is seated where when
the page measures or scrolls.

PR #1507 fixed one such bug.
Picking a card while another card's inline thread was open scrolled to the
passage before the thread moved, so the passage then shifted up under the top
bar.
The fix (`reveal` seats the thread through `thread::place` before measuring the
passage) was checked by hand only, because no test could run `reveal` ahead of
`thread::seat`'s frame.

A harness needs to:

- mount `review::page` (private `mod review` today) from a browser test, through
  a test entry point or by making the module public,

- answer the page's requests (the review detail and the rendered file) from
  fixed responses instead of a server,

- lay the page out at a wide viewport, where threads sit in the file's text,

- let a test run queued animation-frame callbacks in a chosen order, or at least
  wait them out.

- [ ] Harness that mounts the review page against stubbed API responses

- [ ] Regression test for PR #1507: with a tall thread open under a passage near
      the top, pick a card whose passage is lower down, run the `paint` frame
      before `thread::seat`'s, and assert the `jp-focus` range's top sits at
      `REST` (96px)
