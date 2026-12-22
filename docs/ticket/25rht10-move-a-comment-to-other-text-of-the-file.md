# Move a comment to other text of the file

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-20
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=140
- **Label**: type=pre-rfd

A comment whose text changed is outdated: its card says "Changed in version N;
last seen in version M", and its passage is whatever replaced the text, if
anything did.
When an unrelated edit moved or rewrote the commented text, the comment's intent
is still clear to the reviewer, but the page no longer shows it where it
belongs.

A pass still sends an outdated comment: its heading says `outdated since version
N`, and it quotes the text as it read when the comment was written.
The assistant has to find where that text went on its own; nothing says where it
moved (`render::place`, `render::excerpt`).

The reviewer should be able to say where the comment belongs now: open the
comment, choose **Move**, select the text, and confirm.

## To decide

- **Which comments move.** A draft's anchor can be rewritten, as `Review::edit`
  rewrites its body.
  A sent comment's anchor is what the assistant answered, so moving it should
  leave a record (the old anchor kept, or a reply saying it moved).
  A delegated review's proposal isn't the reviewer's to edit today
  (`unsent_proposal` refuses edits), but its anchor is.
- **What the next pass says.** A moved comment's heading names its new place,
  and perhaps the text it was written on as well, so the assistant sees both.
- **The API.** An anchor in `PATCH /api/reviews/{id}/comments/{number}`, or an
  endpoint of its own, and `jp review comment --move --at`.
- **The UI.** A **Move** action on the card that arms the next selection, and
  the selection's actions offering "Move #5 here" in place of "Comment".

Independent of moving: an outdated comment's heading in a pass could name where
its successor lines are when the diff knows (`view::replaced`), which helps when
the text was rewritten in place.
