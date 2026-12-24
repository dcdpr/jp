# A comment's change diff compares unlike ranges

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=140
- **Label**: type=bug

An outdated comment's card shows "Changed in pass N" with a diff whose two sides
cover different ranges, so rewritten lines appear as additions with no matching
removals.

Seen in a review: the comment covered part of a list's second bullet, the pass
rewrote both bullets, and the card showed only the second bullet as removed but
both as added.

## Cause

`card::outdated` diffs two unrelated ranges:

- The removed side is `comment.excerpt`: the exact character range the comment
  was written on, which can start and end mid-line (`On a worker thread**,
  ...`).
- The added side is the latest reply's change anchor (`layout::reply_change`),
  or the full replacement lines of the diff hunk (`view::replaced`,
  `LineMap::successor`).
  Both are whole lines, and either can extend well past the commented text.

## Fix

Compare matching ranges: diff the full lines from the original version against
the lines that replaced them.
`LineMap::predecessor` widens the comment's lines to each modified or deleted
hunk overlapping the anchor (the old-version counterpart of
`LineMap::successor`), and `wire::Replaced::was` carries that text.
The card diffs `was` against `text`, regardless of the reply's change range.

- [x] Failing test with a comment on part of a hunk that also changed
      neighboring lines
- [x] Both sides of the card's diff cover the same hunk
