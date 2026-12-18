# 24-bit color codes garble a 256-color terminal

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_printer
- **Label**: package=jp_term
- **Label**: type=bug

JP writes 24-bit color escape sequences (`38;2;r;g;b`, `48;2;r;g;b`) regardless
of what the terminal supports.
A terminal without 24-bit color, such as Apple Terminal, misreads them, and
syntax-highlighted output turns into noise.

This has not been reproduced in a 256-color terminal for this ticket.
It follows from what JP writes: `jp_md::format::escape_tokens` emits a 24-bit
escape for every highlighted token, and nothing downstream changes it.

## What exists

`Printer::true_color()` is `false` unless `COLORTERM` is `truecolor` or `24bit`
(`jp_cli::terminal_colors::supports_true_color`).
Two renderers read it and map their own colors to the 256-color palette with
`jp_term::color::Color::to_ansi256`: the reasoning background
(`ChatRenderer::reasoning_background`) and the base background used to shade
table stripes (`formatter_from_config`).
Every other color is written as resolved: highlighted code, stylesheet colors
from an RGB theme or a hex config value, colors in tool output and in pasted
text that [RFD 096] lets through, and markdown formatted by a plugin in its own
process.

## Fix

Decided in the discussion under T-1xfj8xb: one translation stage in the
printer's worker, wrapped around its three writers (`out`, `err`, and `tty` in
`Worker`), installed only when the terminal lacks 24-bit color.
Everything the printer writes ends at one of the three: ordinary output after
the output floor, widget drawing, which skips the floor, and status-region
frames, which are written straight to `err`.
Translating at each source instead omits colors that JP did not produce itself.

- **Separate from the output floor.** The floor does not parse under
  `style.sanitize = "off"`, and a terminal's color depth has nothing to do with
  that setting.
- **Only color parameters change.** An RGB color in an SGR sequence becomes the
  nearest palette entry (`Color::to_ansi256`), and every other byte is forwarded
  as written.
  Because widget drawing passes through this stage, it must not drop or reorder
  cursor movement sequences.
- **State is kept across writes.** The typewriter writes a character at a time,
  so a sequence arrives in pieces.
- **Detection stays `COLORTERM`, with no config key.** A conversation stores its
  config, and a terminal's color depth is not a property of a conversation.
  A 24-bit terminal that does not set `COLORTERM` gets the nearest palette
  color, which is safe on both kinds of terminal.

<!-- end list -->

- [ ] Add the stage to `jp_printer` and install it around `out`, `err`, and
      `tty` when `Printer::true_color()` is `false`.
- [ ] Translate the foreground (`38`), background (`48`), and underline color
      (`58`), in their semicolon and colon forms.
- [ ] Test a sequence split across writes, typewriter output, a widget frame
      that passes through unchanged apart from its colors, and highlighted code.

## Left as it is

The two renderers keep their own mapping.
Table stripes are shaded within the palette (`jp_md::preset::stripe_bg`),
because a tint a few percent from its base can land on the base's own palette
entry when the two are mapped separately, and inside reasoning the base is the
reasoning background.

## Not covered

- 16-color terminals.
- Output that never reaches the printer: eight prompts (T-0ffsv2r) and the final
  error line (T-1nj87v2).
  T-1dhk8ac is the lint for that.

## Order

#1460 rewrites much of `jp_printer/src/printer.rs`.
Start after it merges.

[RFD 096]: ../rfd/096-terminal-output-sanitization-for-untrusted-content.md
