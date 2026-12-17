# Route review comments to different assistants

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: relevant-rfd=150
- **Label**: type=pre-rfd

A pass sends every pending comment to one conversation, under one persona.
Some comments are about substance and some about prose, and the workspace has a
`prose` persona that writes better than the technical one.
To fix prose, the reviewer has to edit the file outside the review.

[RFD 150] gives delegated reviews named profiles (a persona and config each).
The same profiles could drive passes.
Approaches to compare:

1. **Per-comment routing.** A comment names a profile (a picker in the composer,
   or a default by label); a pass sends each comment to its profile's
   conversation.
   Simple, but two profiles may edit the same lines in one pass.
2. **Chained passes.** A pass runs the technical profile, then hands its changes
   to the prose profile, which may only reword.
   The reviewer sees two diffs (technical, then prose) and approves the end
   state.
   A reply can go to either: a technical correction reruns both, a prose
   correction reruns the second on top of the first.
3. **Both**, with routing deciding who answers and an optional prose stage after
   any change.

Chained passes match the workflow most closely: review the technical change and
the prose separately, while seeing the combined result.
This requires the review to record which profile produced each version and
reply, and the changes view to step through a pass's versions one stage at a
time.

This needs an RFD, building on RFD 136's passes and RFD 150's profiles.

[RFD 150]: ../rfd/150-delegated-review.md
