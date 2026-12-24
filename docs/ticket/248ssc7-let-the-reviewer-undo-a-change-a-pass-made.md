# Let the reviewer undo a change a pass made

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=140
- **Label**: type=pre-rfd

A pass answers each comment it was sent and edits the files.
The reviewer can reply, resolve, or reopen the comment, but has no way to say
"take this change back".
Endorse and Dismiss exist only for a delegated review's proposals, which haven't
touched the files yet.

Two approaches, which require different designs:

1. **Immediate revert.** The UI undoes the change in the working tree.
   Because the review stores both versions, it can apply the inverse hunk and
   record a new version.
   This is fast and direct, but it can conflict with later edits on the same
   lines and reverts entire rewrites even when the reviewer only dislikes part
   of a change.
2. **Reject for the next pass.** A verdict on the assistant's reply, sent with
   the next pass like a reply ("rejected: put back the earlier wording, keep
   X").
   The assistant performs the revert with context, and the comment's thread
   records why.

The second fits the review model (every file edit comes from a pass) and records
a reason.
The first matches what "reject" means in most review tools.
The design should choose one, or offer an immediate revert as a shortcut that
also records a rejection.

Open questions:

- What happens to the comment: reopened, or a new state?
- A pass's change can answer several comments, and one comment can be answered
  by changes in several places (reply change anchors name one range).
- How a rejection appears in the changes view.
