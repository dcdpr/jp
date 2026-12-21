# List the attachments the model still sees

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: relevant-rfd=065
- **Label**: type=enhancement

Once attachments are recorded on the turn (T-24t2b2p), a summary that replaces a
turn replaces that turn's attachments with it.
`jp attachment ls` lists the declarations in the conversation's config, so it
keeps listing an attachment the model no longer reads.

This is a proposal, not a decision, and not part of the attachment work of
T-1xt7t6v.

One option: `jp attachment ls --compacted`, like `jp conversation print
--compacted`, which lists only the declarations that a resource in the compacted
view names.
