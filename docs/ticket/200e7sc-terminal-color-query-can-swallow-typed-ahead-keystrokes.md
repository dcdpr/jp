# Terminal color query can swallow typed-ahead keystrokes

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-09
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_term
- **Label**: type=bug

At startup JP asks the terminal for its colors (OSC 10/11 followed by DA1,
through `terminal-colorsaurus`, in `jp_cli::terminal_colors::Probe`).
Keys typed before the answer arrives can be lost: typeahead, keystrokes typed
while an earlier command ran (`cargo build && jp query …`), or input pasted
just before `jp` starts.

`terminal-colorsaurus` reads the reply with `read_until(ESC)`, so any bytes
already waiting in the tty input queue become part of the reply buffer.
The reply then fails to parse (`Error::Parse`), the probe reports no colors, and
the typed bytes are gone.
Its `BufReader` can also read past the DA1 reply and drop what follows.

Raised in review of PR #1447 (comment 4848836519).
Not yet seen in practice.

## What the user sees

- The keys they typed ahead never reach the shell or the JP prompt.
- That run draws reasoning without a background and code in the dark theme,
  since the colors were not detected.

Both end with the run.

## Other tools

`delta` calls the same crate with default options whenever stdout is a terminal
and does nothing about typeahead, so this is the usual trade-off for OSC 11
detection.
Editors such as Neovim avoid it by owning the input stream and parsing the reply
among other keys, which a one-shot CLI cannot do for the shell that reads next.

## Possible fix

- Skip the query when the tty already has pending input (`ioctl(FIONREAD)` on
  Unix) before `Probe::start` sends it.
  In canonical mode Linux may count only complete lines, so a partly typed line
  could still be lost; a pty test should confirm what survives.
- Pushing the bytes back (`TIOCSTI`) is not an option: modern kernels restrict
  or disable it.

Done when keystrokes typed before `jp` starts reach whatever reads the terminal
next, pinned by a pty test, or this is closed as not worth the code after living
with it.
