# Make links in rendered markdown clickable

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: package=jp_printer
- **Label**: package=jp_term
- **Label**: relevant-rfd=084
- **Label**: type=enhancement

A link in rendered markdown is its underlined label, followed by its address in
parentheses when the label is not the address:

```text
release notes (https://example.com/notes)
```

The label is plain text, so following the link means selecting the address by
hand.
Wrap the label in an OSC 8 hyperlink to the address, so that a terminal that
supports them opens it on a click.

## The address stays on screen

The label is the author's choice of words, and in an assistant's reply the
author is untrusted ([RFD 096]).
A label that reads `github.com` over a link to another host is only caught while
the address is printed next to it.
The hyperlink is added to the label, and the address is printed as it is now.

## What exists

- `jp_term::osc::hyperlink` builds the sequence.
- `jp_term::ansi::segments` reads an OSC 8 sequence as a single escape.
- The table formatter drops a hyperlink it cannot close when it truncates a
  header cell.

## What is missing

- `TerminalWriter` restores SGR attributes across a wrapped line through
  `AnsiState`, which knows nothing of an open hyperlink.
  A label that wraps has to close the hyperlink before the line break and reopen
  it after the next line's prefix.
- The URL needs the same `sanitize_decoded` filtering as the printed URL before
  being placed in the OSC 8 sequence.
- Not checked: whether `style.sanitize = "strip"` lets an OSC 8 sequence the
  renderer adds reach the terminal.
- A setting.
  `style.markdown.elements.link` is where it belongs, and `style.code.file_link`
  (`off`, `full`, `osc8`) is the precedent for its values.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T21:27:27Z

Implemented as `style.markdown.elements.link.hyperlink`, with values `off`,
`auto`, `osc8-safe`, and `osc8`:

- `osc8-safe` links the label and keeps the URL printed after it, as this ticket
  proposed.
- `osc8` links the label and omits the URL, for terminals that preview a link's
  address before opening it (Ghostty, for one).
- `auto` is `osc8-safe` when stdout is a terminal that
  `jp_term::osc::supports_hyperlinks` recognizes from the environment
  (`$TERM_PROGRAM`, `$TERM`, `$VTE_VERSION`, `$WT_SESSION`, `$KONSOLE_VERSION`,
  `$DOMTERM`), and `off` otherwise, including inside tmux and screen.

The field is optional, and unset means `auto`.
A conversation's stored config therefore holds no value for it, and a
`hyperlink` set later in a user or workspace config file applies to existing
conversations as well.

Answers to the open points:

- Wrapping: `TerminalWriter` ends the hyperlink before every line break, whether
  hard or soft-wrapped, and starts it again ahead of the next visible character,
  after the line's prefix.
  Wrapped table cells do the same.
- The hyperlink target is the URL after `sanitize_decoded`, the same URL that is
  printed.
  `hyperlink_start` also removes control characters.
- `style.sanitize = "strip"`: model output is filtered before formatting, and
  the printer's output floor lets OSC 8 through, so the renderer's hyperlink
  reaches the terminal while a raw OSC 8 in the message is dropped.
  `chat_tests::a_link_label_is_a_hyperlink_on_a_terminal_that_shows_them` covers
  both.

Also changed: link labels are underlined only when they are hyperlinks.
An explicit `label.underline` setting takes precedence.
Destinations without a URL scheme, such as relative paths, are never hyperlinks.
Any URL scheme is linked; the terminal decides which schemes it opens.

[RFD 096]: https://jp.computer/rfd/096
