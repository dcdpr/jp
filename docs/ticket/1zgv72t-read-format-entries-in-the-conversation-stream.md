# Read format entries in the conversation stream

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=storage
- **Label**: package=jp_conversation
- **Label**: relevant-rfd=144
- **Label**: type=task
- **Parent**: T-1zgtyw2

RFD 144, step 1.

**Starts**: once RFD 144 is Accepted.
Needs nothing else, and can run in parallel with any other item of T-1xt7t6v.

Recognize the `format` stream entry, check the names it requires against the
requirements this build implements (none yet), and stop with the message RFD 144
gives when one is unknown.
A build without this step preserves the entry as an unknown type, so this ships
alone and as early as possible.

- [ ] Read every `format` entry of a stream before any other entry
- [ ] Report an unknown requirement by name
- [ ] Add a fixture of a stream with a `format` entry, and one with an unknown
      requirement

No other ticket waits for this.
RFD 065 phase 3 stores resources without a `format` entry (T-24t2b2p).
Older versions of `jp` fail on the array form of `content`, and every version
that reads `format` entries also reads that array form.
