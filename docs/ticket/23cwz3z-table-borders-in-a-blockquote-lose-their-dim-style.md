# Table borders in a blockquote lose their dim style

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=bug

In a table inside a blockquote, the `|` that opens each row is drawn in the
terminal's normal intensity instead of `style.markdown.elements.table.border`
(dim by default).

The renderer writes a table line's escapes through
`TerminalWriter::write_escape` before the line is opened, so the border's
opening `\x1b[2m` lands ahead of the quote prefix.
`write_prefix` then draws `> ` and transitions back to the writer's tracked
attributes, which don't include the dim it never saw, and emits `\x1b[22m` right
before the `|`.

The same ordering puts any escape at the start of a table line ahead of the
prefix.
A striped row avoids it for its background by going through `push_style`, which
updates the tracked attributes; the border style does not.

- [x] Reproduce with a render test: a table in a `>` quote with the default dim
      border
- [x] Make escapes that open a table line land after the line's prefix
