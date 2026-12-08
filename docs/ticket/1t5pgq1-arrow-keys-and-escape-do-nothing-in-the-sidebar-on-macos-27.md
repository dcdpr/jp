# Arrow keys and Escape do nothing in the sidebar on macOS 27

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-28
- **Label**: client=macos
- **Label**: type=bug

On macOS 27.0.1, clicking a conversation in the sidebar and then pressing Down
does not move the selection, and Escape does not clear it.

To reproduce: `just run-app`, click a conversation, press Down.

Two UI tests in `UISuite/ConversationListTests` catch it and are correctly red:

- `arrowKeysMoveSelection()`: the down arrow never moves the selection from
  Release notes to Config pipeline.
- `editCopyLinkFollowsTheSelection()`: Escape never clears the selection, so the
  transcript stays up.

Other key presses reach the app: Cmd-A and Delete in the filter field, Cmd-W,
Escape in a context menu, and Cmd-Down in the transcript all work.
Only the keys that have to land on the sidebar `List` fail: Down moves its
selection, and Escape clears it through `.onExitCommand` in
`ConversationList.swift`, which has not changed since August.

Leading hypothesis, not yet verified: after the click, the sidebar `List` is not
the window's first responder.
The selectable transcript `NSTextView` (`TranscriptTextView.configure`) is the
likely taker, since it is created when the detail pane appears.

- [ ] Log `window.firstResponder` after a click to confirm which view holds
      focus
- [ ] Keep keyboard focus on the list after a click, with the transcript still
      selectable when clicked
- [ ] Both UI tests pass under `swift_test_ui`
