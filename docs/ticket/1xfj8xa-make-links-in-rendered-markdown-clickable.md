# Make links in rendered markdown clickable

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=enhancement

A link in rendered markdown is its underlined label, followed by its address in
parentheses when the label is not the address:

```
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
- The address needs the filter the printed address already goes through
  (`sanitize_decoded`) before it is put in the sequence.
- Not checked: whether `style.sanitize = "strip"` lets an OSC 8 sequence the
  renderer adds reach the terminal.
- A setting.
  `style.markdown.elements.link` is where it belongs, and `style.code.file_link`
  (`off`, `full`, `osc8`) is the precedent for its values.

[RFD 096]: https://jp.computer/rfd/096
