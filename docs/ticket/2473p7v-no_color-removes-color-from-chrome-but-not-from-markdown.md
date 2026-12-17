# NO_COLOR removes color from chrome but not from markdown

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_printer
- **Label**: type=bug

With `NO_COLOR` set, part of JP's output loses its colors and part keeps them.

- **Loses them:** chrome styled through crossterm's `Stylize`, which most of
  `jp_cli` uses. crossterm checks `NO_COLOR` itself
  (`Colored::ansi_color_disabled`).
- **Keeps them:** everything that writes SGR itself: markdown and syntax
  highlighting (`jp_md`), the reasoning background, and table stripes.

Nothing in JP's own code reads the variable.
Not seen in a terminal: it follows from crossterm's documented behavior and from
no crate under `crates/` naming `NO_COLOR`.

## Wanted

With `NO_COLOR` set to a non-empty value, JP writes no foreground or background
color on any stream.
Bold, dim, italic, and underline stay: the convention asks for color to go, not
styling.

## Direction

JP honors the variable itself, in one place, and a dependency's own handling of
it is switched off.

- **One place.** The color-depth stage of T-2473khk sits around every writer the
  printer has.
  "No color" is one more depth for it: it drops the color parameters of an SGR
  sequence and keeps the attributes.
- **crossterm's check is switched off** with
  `crossterm::style::force_color_output(true)` at startup, so chrome and
  markdown are treated alike.
  Its handling also costs more than the color: where a color would be it writes
  an empty SGR (`\x1b[m`), which resets every attribute set before it.
- **The switch waits for the direct writers.** `force_color_output` turns
  crossterm's check off for the whole process, including output that never
  reaches the printer's stage: the eight prompts of T-0ffsv2r and the final
  error line of T-1nj87v2.
  Switched off before those reach the printer, any crossterm color they write
  comes back under `NO_COLOR`.
  Until then crossterm keeps its own check beside the stage, which is safe since
  both only drop color, at the cost of the reset above.
- **Prompts are covered.** `inquire` and `reedline` are forks that draw to a
  writer JP hands them (`prompt_with_writer`, `Reedline::with_output`), and JP
  hands them the printer's prompt writer.
  What they draw passes the stage like any other output, whether or not they
  read `NO_COLOR` themselves.
  Not checked: whether the forks link the crossterm that `force_color_output`
  switches.

## Open questions

- **Renderers have to know too.** A shaded element is drawn differently without
  its shade: [RFD 084] keeps the fences of a rendered code block that has no
  background, and leaves inline code unpadded.
  Removing the background at the writer leaves a label line and padding with
  nothing behind them.
- **Shades that carry meaning.** The reasoning background and table stripes mark
  a region and a row by color alone.
  Table stripes have a fallback for an unknown background, a border at normal
  intensity; reasoning has none.
- **`CLICOLOR` and `CLICOLOR_FORCE`.** Not asked for.
  Whether a stream gets escape sequences at all is [RFD 104]'s subject.

## Order

After T-2473khk.
Turning crossterm's check off also waits for T-0ffsv2r and T-1nj87v2.

[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 104]: ../rfd/104-terminal-capability-and-promptability-signals.md
