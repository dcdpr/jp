# Typed Resource Model for Attachments

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_attachment
- **Label**: package=jp_cli
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: tracking-rfd=065
- **Label**: type=tracking

Tracks RFD 065.
Filed before the RFD is accepted so its phases are ready to hand off.
T-24t2b2p implements phases 1 to 3 in one branch without waiting for RFD 065 to
be accepted.

Phases 1 to 3 have tickets under this one.
They remove the most frequent cause of rejected requests on Claude Fable 5.2:
attachments that change the first user message (T-1xt7t6v).

- [ ] Phase 4: remove the `Attachment` type, once every consumer reads
      `Resource`

RFD 066 Phase 7 (snapshots through the blob store) and RFD 143 Phase 5
(snapshots through the content mapping) follow under their own RFDs.
