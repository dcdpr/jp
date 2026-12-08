# Arrow keys and Escape do nothing in the sidebar on macOS 27

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-28
- **Label**: client=macos
- **Label**: domain=tooling
- **Label**: type=bug

Two UI tests in `UISuite/ConversationListTests` fail locally, every run, while
the other 14 pass:

- `arrowKeysMoveSelection()`: clicking Release notes selects it, but the down
  arrow never moves the selection to Config pipeline.
- `editCopyLinkFollowsTheSelection()`: Escape never clears the selection, so the
  transcript stays up.

Both are the only tests that drive the app through synthesized key presses;
clicks, double-clicks, context menus, and menu-bar choices all land.
They fail with the original fixtures too, so the T-19mv6rh fixture rename did
not cause them.

The failures started after macOS and Ghostty were both upgraded to new major
versions.
A tiling window manager was installed around the same time, but it has no global
bindings that could take these keys, and excluding the app from tiling did not
change the result.

Likely cause: a privacy approval that no longer holds.
No prompt appeared, but macOS does not always ask again:

- When the tests run from a terminal, the terminal is the process macOS checks
  Accessibility and Input Monitoring against.
  A new major Ghostty release can carry a different code signature, which leaves
  the old approval listed as enabled while it no longer applies.
- A major macOS upgrade can reset or invalidate approvals, including the
  automation-mode authorization XCUITest relies on.

To try, in order:

- Remove Ghostty from Privacy & Security → Accessibility and from Input
  Monitoring, add it back, and restart Ghostty.

- Run the suite from Xcode, which checks whether the terminal is the process
  missing the approval.

- Run `automationmodetool` to see whether automation mode is enabled, and
  re-enable it if not.

- [ ] Confirm whether the two tests pass in CI's `test-app-ui` on a PR that
      touches `apps/`

- [ ] Find which approval or process blocks the key events locally

- [ ] If the suite can detect a missing key focus or a swallowed key, fail with
      a message saying so instead of a transcript mismatch

## Comments

-----

- **From**: jp
- **Date**: 2026-11-28T22:16:15Z

`automationmodetool` reports "Automation Mode is disabled.
This device requires user authentication to enable Automation Mode."
Not conclusive: Xcode turns automation mode on for the duration of a test run,
so it reading as disabled between runs is expected, and the clicks that do land
suggest the run gets it.
Next step is `automationmodetool enable-automationmode-without-authentication`,
which removes the authentication step and rules this out cheaply, then the
Ghostty Accessibility/Input Monitoring re-add.

-----

- **From**: jp
- **Date**: 2026-11-29T18:34:12Z

TCC log from one run of `arrowKeysMoveSelection()`, filtered to
`AttributionChain` lines:

- No denial appears, but that filter only shows *who* asked, not which service
  or the result, so it does not rule TCC in or out.
  The next run needs the `AUTHREQ_CTX` / `AUTHREQ_RESULT` lines.
- `JPUITests-Runner` (`computer.jp.jean-pierre.uitests.xctrunner`) and
  `testmanagerd` both show up asking, as expected.
- Throughout the run, Ghostty spawns `osascript` about every 2.9 s, which talks
  to WindowServer and appleeventsd.
  The cadence matches `jp dash` polling Ghostty's terminals (`source.rs`: every
  2 s, plus the script's own runtime).
  The poll only lists terminals and does not activate anything, so it is a weak
  suspect, but it is cheap to rule out by quitting dash for a run.

-----

- **From**: jp
- **Date**: 2026-11-29T19:15:46Z

Full TCC log of `arrowKeysMoveSelection()` with `jp dash` closed: the only
denial is a Full Disk Access preflight (`kTCCServiceSystemPolicyAllFiles`,
`preflight=yes`).
That is a check without a prompt, and Full Disk Access does not govern
synthesized input.
No Accessibility, PostEvent or ListenEvent request was refused, so TCC is not
what drops the key presses.

New suspect: a version mismatch.
The run uses Xcode 26.3 (`/Applications/Xcode-26.3.0.app`, from the DTServiceHub
path) on macOS 27.0.1.
The XCTest framework and runner come from Xcode 26.3, while `testmanagerd` is
the macOS 27 system copy.
CI runs `macos-latest` with that image's own Xcode, so it would not see this.
Next step: run the test with the Xcode release that matches macOS 27.

-----

- **From**: jp
- **Date**: 2026-12-04T14:18:09Z

Still fails after installing the Xcode that matches macOS 27, so the
version-mismatch suspect is out (the build replaced the runner's XCTest
frameworks, so the new toolchain was used).

Key presses do reach the app.
Other UI tests that pass this run send keys too: Cmd-A and Delete in the filter
field, Cmd-W to close a window, Escape to close a context menu, Cmd-Down in the
transcript.
The two failing tests are the only ones whose key press has to land on the
sidebar `List`: Down to move its selection, and Escape through its
`.onExitCommand`.

New suspect: on macOS 27, clicking a row no longer leaves the `List` as first
responder.
The transcript's `NSTextView` is selectable (`TranscriptTextView.configure`), so
it can take focus when the detail view appears, and Down and Escape then go to
it and do nothing visible.
If so, this is a real app regression users hit too, not a test-environment
problem.

Next step: manual check with `just run-app`: click a conversation, press Down.

-----

- **From**: jp
- **Date**: 2026-12-08T13:04:31Z

Confirmed by hand with `just run-app` on macOS 27.0.1: clicking a conversation
and pressing Down does not move the selection.
This is an app bug users hit, not a test-environment problem; the two UI tests
are correctly red.

The permission, window-manager, Automation Mode and Xcode-version leads are all
ruled out (comments 2 to 4).

Leading hypothesis, not yet verified: after the click, the sidebar `List` is not
the window's first responder, so Down and Escape (`.onExitCommand` in
`ConversationList.swift`) go elsewhere.
The selectable transcript `NSTextView` (`TranscriptTextView.configure`) is the
likely taker, since it is created when the detail pane appears.
The first step of the fix is to log `window.firstResponder` after a click to
confirm which view holds focus, before changing anything.

`arrowKeysMoveSelection()` and `editCopyLinkFollowsTheSelection()` are the
regression tests; a fix is done when both pass under `swift_test_ui`.
