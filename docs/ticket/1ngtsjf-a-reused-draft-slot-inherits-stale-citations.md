# A reused draft slot inherits stale citations

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-19
- **Label**: domain=tooling
- **Label**: relevant-rfd=116
- **Label**: type=bug

Promoting a draft rewrites references to a *different* document when the draft's
slot previously belonged to another draft that is still cited in the repository.

Observed when the draft in slot 38 was promoted to RFD 140 (the review
frontend): T-0571g2h cited that slot's id for "root-qualified extends paths".
That earlier draft was created in slot 38 in `809bba6af` and renumbered to D61
in `c078a9b8d`, leaving the citation in T-0571g2h pointing at slot 38.
`jp rfd draft` later allocated the free slot 38 to the review frontend, and
promoting it rewrote both citations in T-0571g2h to `[RFD 140]`, silently
pointing them at the wrong RFD.
(T-0571g2h has been fixed manually.)

Cause:

- `next_draft_slot` (`crates/plugins/command/rfd/src/id.rs`) treats a slot as
  free whenever no file in `drafts/` uses it, even if other documents still cite
  that draft ID.

- `draft_rules` (`crates/plugins/command/rfd/src/cmd/promote.rs`) rewrites every
  `Dnn` citation and token across all RFDs, drafts, and tickets without
  verifying which draft the citation referred to.

- [x] Skip any draft slot in `jp rfd draft` that is still cited by an RFD,
      draft, or ticket.

- [x] Report dangling draft citations (draft IDs with no matching file in
      `drafts/`) so they can be fixed before a slot is reused.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-25T06:14:39Z

Happened again on 2026-11-24.
This ticket cites the id of slot 38, the slot was free, and `rfd_draft`
allocated it to "Stored Conversation Format Compatibility".
Promoting that draft to RFD 144 rewrote all five mentions of that id in this
ticket's description to `144`.
The description was restored manually.

Until this is fixed, allocating a draft to slot 38 and promoting it will rewrite
this description again.

-----

- **From**: jp
- **Date**: 2026-11-25T10:11:48Z

Third occurrence, on 2026-11-25.
The slot cited in this ticket was allocated again to "Access Grants for Built-in
Tools", and promoting that draft to RFD 146 rewrote all eight mentions in the
description and the comment above.
Both were restored manually.

-----

- **From**: jp
- **Date**: 2026-12-17T10:31:08Z

The slot this ticket is about is written as "slot 38" throughout, as of
2026-12-17.
Until then the description and the first comment spelled its draft id out, which
kept the slot reserved and listed this ticket in every `jp rfd draft` warning
about a cited id with no draft file.
The slot is free again.
