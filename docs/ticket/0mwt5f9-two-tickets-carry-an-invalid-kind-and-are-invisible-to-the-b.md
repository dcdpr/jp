# Two tickets carry an invalid Kind and are invisible to the board

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: domain=tooling
- **Label**: type=bug

Two ticket files declare `- **Kind**: Enhancement`, which
`crates/internal/ticket` has never accepted:

- `docs/ticket/0dkq3ba-per-tool-delay-for-the-progress-window.md`
- `docs/ticket/0dkq3bb-tool-chrome-visibility-uses-two-names-and-two-polarities.md`

`Kind::from_str` (`crates/internal/ticket/src/lib.rs`) accepts `bug`, `feature`,
and `chore`.
Anything else is a `ParseError::InvalidValue`, so `store::list` returns these
two as `Err` entries and every filter in `ticket_list` skips them.
They surface only as a footnote:

```
Unreadable ticket files:
- docs/ticket/0dkq3ba-...: `Enhancement` is not a valid `Kind` value.
- docs/ticket/0dkq3bb-...: `Enhancement` is not a valid `Kind` value.
```

`ticket_show`, `ticket_close`, `ticket_comment`, and `ticket_label` all refuse
them too, so the tickets cannot be worked through the tools at all.

## Cause

Both files were written by hand, not by `ticket_create`: they landed in
`17d4a9bc` ("feat(printer, cli): Add printer-owned status regions"), which is
the only commit that has ever touched either file.
`Enhancement` is a *label* in this repository (`type=enhancement` in
`docs/ticket/.labels.json`), not a Kind, so whoever wrote them reached for the
wrong axis.

## Suggested fix

Two parts, and the second is the one that keeps this from recurring:

1. Repair the two files: pick a valid `Kind` for each and add `- **Label**:
   type=enhancement` to keep the intent.
   Both describe changes to existing behaviour rather than defects, so `feature`
   is the likely answer, but that is the ticket author's call to make, not a
   mechanical one.
2. Fail CI on an unreadable ticket.
   Nothing currently checks that every file in `docs/ticket/` parses, which is
   why these sat unreadable since 2026-09-07.
   The docs build already loads the board
   (`docs/.vitepress/loaders/tickets.data.js`); a check that refuses an `Err`
   entry would have caught it on the commit that introduced it.

## Note

Part 2 is the part worth testing: a fixture directory with one malformed ticket,
asserting the check reports it and exits non-zero.
Repairing the two files is a one-time edit with nothing to regress.
