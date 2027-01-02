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
They share only the store, so neither can tell the other that something changed.

Automated reviews (T-2cce28n) work around this in two places:

- The process driving an automated review reads the review again every second
  while it waits for a run to be due (`automate::RECHECK`), to learn that a
  write by another process ended the automated review.
- The driver holds a second lock, `.automation`, so other processes can tell a
  waiting automated review from an abandoned one.

Both go away with one writer: when `.serve` names a running server, a `jp
review` command forwards its write to that server over the HTTP API instead of
writing the store itself.
The server then sees every write in its own process and wakes its driver through
the channel it already has.

Questions to settle before starting:

- What a command does when the server it found is gone by the time it writes.
- Whether `jp review automate` and `jp review submit` in a terminal become
  clients of the server too, or keep driving their own turns.
- How this fits T-1sndsgh, which makes one server serve every checkout.

The browser's own 500 ms poll of `GET /api/reviews/{id}` ([RFD 140]) is a
separate matter: replacing it with server push does not depend on this.

[RFD 140]: ../rfd/140-browser-frontend-for-the-review-engine.md
