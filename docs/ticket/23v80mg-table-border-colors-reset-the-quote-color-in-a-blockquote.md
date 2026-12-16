# Table border colors reset the quote color in a blockquote

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=bug

In a table inside a blockquote, a border with a foreground color of its own
(`style.markdown.elements.table.border.fg`, or `stripe_border.fg` on a striped
row) closes with `\e[39m`, which returns the text to the terminal's default
foreground.
The cell text after that border is then drawn in the default color instead of
the quote color (`style.markdown.elements.blockquote.body`, the theme's gutter
color by default).
The default dim border closes with `\e[22m` and leaves the quote color alone,
which is why the default configuration does not show this.

`jp_md::table::format_table` computes the escapes of its borders from a base
state that holds only the background under the table (`on_default`, and
`StripedRow::base` for striped rows), so a border's close returns to no
foreground at all.
The base should be the writer's active state where the table starts, quote
foreground included, so every escape a table emits returns to it.

Raised in review of #1474, whose example configuration sets `stripe_border = {
fg = "cyan" }`.

- [ ] Reproduce with a render test: a quoted table with `border.fg` set, and one
      with `stripe_border.fg` set on a striped row
- [ ] Start a table's border and cell escapes from the writer's active style
