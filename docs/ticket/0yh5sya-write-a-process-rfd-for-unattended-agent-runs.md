# Write a process RFD for unattended agent runs

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-10-06
- **Label**: domain=tooling
- **Label**: type=task

Once the loop harness (T-0yh5hqj) and the rustqual mission (T-0yh5sy9) have run
for real, write a Process RFD describing how JP runs unattended agent work.
Write it from what actually happened, not ahead of time.

Cover:

- what a mission is and how to add one;
- when the harness may discard an iteration by resetting its own branch, and why
  the assistant itself never rewrites history;
- memory across conversations: the ledger, the attempted and rejected lists, and
  rotation;
- how rejected findings and overnight output get reviewed and merged, including
  the expected PR granularity;
- what an unattended run must never touch.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-15T19:35:16Z

W-0r53c6k summarizes a December 2026 post on agent loops, a conference talk, and
their discussion.
While the page evaluates the `jp` binary, these findings from its sources apply
to the points above:

- **What an unattended run must never touch.** The sources' rule is that a loop
  does not rewrite its own instructions; a different actor does.
  One account reports that a restriction given as an instruction was sometimes
  ignored by current models, where the same restriction enforced by the
  surrounding program held.
- **Review granularity.** Cold-read data from one team: 2.4% of changes of ten
  lines or fewer were graded C or worse by the cold-read judge, against 39.5%
  above a thousand lines.
  The judge compares the change (description, diff, and history) with an
  independent read of the diff.
- **How much unreviewed output a run may leave.** Every source caps it, usually
  as open pull requests per loop.
- **Which credentials a run may use.** The thread carries an unverified report
  of providers objecting to unattended use of subscription plans.
  RFD 090 records that subscription use outside the vendor's client is
  tolerated, not granted.
