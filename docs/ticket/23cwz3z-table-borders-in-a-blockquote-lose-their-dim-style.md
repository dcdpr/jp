# Table borders in a blockquote lose their dim style

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=bug

In a table inside a blockquote, the `|` that opens each row was drawn in the
terminal's normal intensity instead of `style.markdown.elements.table.border`
(dim by default).

The renderer wrote a table line's escapes through `TerminalWriter::write_escape`
before the line was opened, so the border's opening `\x1b[2m` landed ahead of
the quote prefix.
Drawing the prefix then transitioned back to the writer's tracked attributes,
which didn't include the dim it never saw, and emitted `\x1b[22m` right before
the `|`.

Fixed by #1472, whose `TerminalWriter::write_with_escapes` opens the line,
prefix included, before recording each escape.
`render::tests::a_table_in_a_quote_keeps_its_opening_border_dim` pins the
behavior.

- [x] Reproduce with a render test: a table in a `>` quote with the default dim
      border
- [x] Make escapes that open a table line land after the line's prefix
