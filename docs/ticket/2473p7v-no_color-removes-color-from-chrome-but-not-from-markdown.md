# NO_COLOR removes color from chrome but not from markdown

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_printer
- **Label**: type=bug

With `NO_COLOR` set, part of JP's output loses its colors and part keeps them.

- **Color removed:** chrome styled through `crossterm`'s `Stylize`, which most
  of `jp_cli` uses.
  `crossterm` checks `NO_COLOR` itself (`Colored::ansi_color_disabled`).
- **Color kept:** everything that writes SGR sequences directly, including
  markdown and syntax highlighting (`jp_md`), the reasoning background, and
  table stripes.

Nothing in JP's own code reads the variable.
This has not been verified in a terminal, but follows from `crossterm`'s
documented behavior and the fact that no crate under `crates/` reads `NO_COLOR`.

## Expected behavior

With `NO_COLOR` set to a non-empty value, JP writes no foreground or background
color on any stream.
Bold, dim, italic, and underline remain, because the `NO_COLOR` convention
disables color rather than text attributes.

## Direction

JP honors the variable itself, in one place, and disables dependencies' own
`NO_COLOR` handling.

- **One place.** The color-depth stage from T-2473khk wraps every printer
  writer.
  "No color" adds another depth that drops the color parameters of an SGR
  sequence and keeps the attributes.
- **`crossterm`'s check is switched off** with
  `crossterm::style::force_color_output(true)` at startup, so chrome and
  markdown are treated alike.
  `crossterm`'s handling also drops more than color.
  In place of a color it emits an empty SGR (`\x1b[m`), resetting every
  preceding attribute.
- **The switch waits for the direct writers.** `force_color_output` turns
  `crossterm`'s check off for the whole process, including output that never
  reaches the printer stage: the eight prompts of T-0ffsv2r and the final error
  line of T-1nj87v2.
  If `force_color_output(true)` is enabled before those writers move to the
  printer, any `crossterm` colors they emit will reappear under `NO_COLOR`.
  Until then, `crossterm` keeps its own check alongside the printer stage, which
  is safe because both strip color (at the cost of the attribute reset above).
- **Prompts are covered.** `inquire` and `reedline` are forks that draw to a
  writer provided by JP (`prompt_with_writer`, `Reedline::with_output`), and JP
  passes them the printer prompt writer.
  Their output passes through the stage like any other output, whether or not
  they read `NO_COLOR` themselves.
  Whether those forks link the same `crossterm` instance that
  `force_color_output` controls has not been checked.

## Open questions

- **Renderers must also check `NO_COLOR`.** A shaded element is drawn
  differently without its shade.
  [RFD 084] keeps the fences of a rendered code block that has no background,
  and leaves inline code unpadded.
  Removing the background at the writer leaves a label line and padding with
  nothing behind them.
- **Shades that carry meaning.** The reasoning background and table stripes mark
  a region and a row by color alone.
  Table stripes have a fallback for an unknown background, a border at normal
  intensity; reasoning has none.
- **`CLICOLOR` and `CLICOLOR_FORCE`.** Out of scope.
  Whether a stream gets escape sequences at all is covered by [RFD 104].

## Order

After T-2473khk.
Turning `crossterm`'s check off also waits for T-0ffsv2r and T-1nj87v2.

[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 104]: ../rfd/104-terminal-capability-and-promptability-signals.md
