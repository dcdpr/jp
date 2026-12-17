# Triage a pass's changes without leaving the changes view

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=140
- **Label**: type=enhancement

After a pass, the review page opens the changes view: the later version with the
lines the pass changed highlighted.
The reviewer cannot triage the pass from there:

- Changed regions are not clickable.
  The changes-view pane only follows links (`write::tap_changed`); comment
  passages are neither drawn nor hit-tested.
- Selecting a comment card leaves the view (`write::pick` sets `changes: None`),
  so the reviewer loses the changed-region highlights the moment they start
  replying or resolving.
  The highlights switch to comment passages, hiding what the pass changed.
- Changes the assistant made outside the commented text (such as a reply saying
  "also rewrote the next paragraph") are only visible in the changes view, which
  the reviewer has just left.

## Proposal

Allow triaging a pass directly in the changes view whenever its target version
matches the review's shown version (`diff.to` equals the shown version, which is
true right after a pass):

- Draw comment passages over the changed regions, highlighting the selected
  comment (`paint` draws only `CHANGED` in this view).
- Hit-test passages in the changes-view pane as `write::tap` does, and render
  the selected comment's thread inline (`thread::inline` returns `None` in the
  changes view).
- Stay in the changes view when a card is selected, leaving it only when the
  comment's passage is not in the compared version.
- Allow a text selection in a changed region to start a comment
  (`take_selection` returns early in the changes view), so the reviewer can
  comment on unrequested changes where they appear.

The unified diff keeps its existing behavior because it has no rendered passages
to anchor.

- [ ] Passages drawn and pickable in the rendered changes view
- [ ] Inline thread in the changes view
- [ ] Picking a card keeps the view when the passage is in it
- [ ] Commenting on a selection in the changes view
