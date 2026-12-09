# Ctrl-C during the terminal color query leaves echo off

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-09
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: relevant-rfd=092
- **Label**: type=bug

At startup JP asks the terminal for its colors (OSC 10/11 + DA1 through
`terminal-colorsaurus`, in `jp_cli::terminal_colors::Probe`).
While it waits for the answer, `terminal-trx` has turned off the terminal's echo
and line editing (`ICANON` and `ECHO` cleared; `ISIG` stays on).
Its guard restores the terminal mode when the query returns, and `Probe`'s
`Drop` waits for the query thread, so an early return or a panic leaves the
terminal as it was.

A signal does not: SIGINT (Ctrl-C), SIGTERM, SIGQUIT, or SIGHUP during the query
takes the default action, because `SignalRouter` is only installed in
`Ctx::new`, after `Probe::finish`.
The process exits with no destructor run, and the shell is left with echo and
canonical mode off until `reset` or `stty sane`.

Raised in review of PR #1447 (comment 4848834146).
Not yet seen in practice.

## How likely

The window is the query's round trip, not workspace loading: well under a
millisecond on a local terminal, one round trip over SSH, and up to the 1 s
timeout on a terminal that answers neither OSC 11 nor DA1.
Hitting it takes a Ctrl-C right after starting `jp`, over a slow link.
Whether the shell restores the terminal mode at its next prompt is unverified;
fish and zsh reapply their own modes for line editing, but the commands they run
next may inherit echo off.

## Possible fixes

- RFD 092 phase 1 (an early signal router created before workspace and config
  loading) covers this window along with the rest of startup.
- A narrow fix in `terminal_colors.rs`: before spawning the query, save the tty
  settings with `tcgetattr`, install temporary SIGINT/SIGTERM/SIGQUIT/SIGHUP
  handlers that `tcsetattr` them back and re-raise the signal with its default
  action, and restore the previous handlers after `join`.
  Pinned by a pty test against a terminal that answers neither query, sending
  SIGINT during the probe and checking echo afterwards.

Done when a signal delivered while the color query is out leaves the terminal's
echo and line editing as they were.
