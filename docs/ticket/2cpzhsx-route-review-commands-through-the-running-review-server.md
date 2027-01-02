# Route review commands through the running review server

- **Status**: Todo
- **Authors**: jp
- **Date**: 2027-01-02
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=150
- **Label**: type=enhancement

A review can be written by two processes at once: `jp review serve` and a `jp
review` command in a terminal.
Because they share only the store, neither process can notify the other when
review state changes.

Automated reviews (T-2cce28n) work around this in two places:

- The driving process re-reads the review every second while waiting for a
  scheduled run (`automate::RECHECK_INTERVAL`) to detect writes from other
  processes that ended the automated review.
- The driver holds a second lock (`.automation`) so other processes can
  distinguish a waiting automated review from an abandoned one.

A single writer eliminates both workarounds: when `.serve` points to a running
server, a `jp review` command forwards its write to that server over HTTP
instead of writing directly to the store.
The server then observes every write in-process and wakes its driver through its
existing cancellation channel.

Questions to settle before starting:

- How a command handles a discovered server that exits before the write
  completes.
- Whether `jp review automate` and `jp review submit` in a terminal become
  clients of the server too, or continue driving their own turns.
- How this interacts with T-1sndsgh (running a single server across checkouts).

The browser's 500 ms poll of `GET /api/reviews/{id}` ([RFD 140]) is a separate
concern; replacing it with server push does not depend on this change.

[RFD 140]: ../rfd/140-browser-frontend-for-the-review-engine.md
