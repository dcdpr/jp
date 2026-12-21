# Mount the review page in browser tests

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: client=web
- **Label**: package=jp-review-ui
- **Label**: type=task

The review UI browser tests (`crates/plugins/command/review/ui/tests/`) cover
only the public modules (`seat`, `highlight`, and `mapping`) against hand-built
HTML.
Nothing mounts the review page itself, so interactions between its effects are
untested, including the order of queued animation frames and where inline
elements are positioned when the page measures or scrolls.

PR #1507 fixed one such bug.
Selecting a comment card while another inline thread was open scrolled to the
passage before the previous thread moved, so the passage shifted up under the
top bar.
The fix (`reveal` repositions the inline thread through `thread::place` before
measuring the passage) was verified manually because no test could run `reveal`
ahead of the `thread::seat` animation frame.

A test harness needs to:

- Mount `review::page` from a browser test (`mod review` is private), either
  through a test entry point or by making the module public.
- Serve fixed responses for the review detail and rendered file requests instead
  of talking to a server.
- Lay out the page at a wide viewport so threads render inline in the file pane.
- Let a test execute queued animation-frame callbacks in a chosen order, or
  await all queued frames.

Tasks:

- [ ] Add a harness that mounts the review page against stubbed API responses.
- [ ] Add a regression test for PR #1507: with a tall inline thread open under a
      passage near the top, select a comment card whose passage is lower down,
      run the `paint` animation frame before the `thread::seat` frame, and
      assert that the top of the `jp-focus` range lands at `REST` (96px).
