# Unhighlighted code is dark on dark on a light terminal

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=bug

A code block shown `rendered` sits on the code background, which comes from
`style.markdown.theme`.
Highlighted code sets a foreground for every token, so it is readable on that
background whatever the terminal's colors are.
Code that is not highlighted sets none: a block without a language, or with one
the highlighter does not know, is written in the terminal's own foreground.

Under the default theme, `gruvbox-dark`, the code background is `#45433d`.
On a light terminal that is the terminal's dark text on a dark band.

Not seen on a light terminal.
It follows from the output the tests pin: a line of plain code in a rendered
block is the background escape, the text, and a reset, with no foreground.

## Where

- `Formatter::render_code_line` in `jp_md::format`, for streamed code: without a
  highlighter, the line is shaded as it is.
- `TerminalFormatter::format_shaded_code_block` in `jp_md::render`, for a block
  formatted in one call.

## Fix

Write unhighlighted code in the theme's plain foreground, which is the color the
highlighter gives a token it has no rule for.
Inline code and the code block label already take their foreground from the
theme.
