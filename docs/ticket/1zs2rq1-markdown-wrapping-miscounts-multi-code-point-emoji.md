# Markdown wrapping miscounts multi-code-point emoji

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: package=jp_term
- **Label**: type=bug

`TerminalWriter::output` in `crates/jp_md/src/writer.rs` advances its column one
`char` at a time with `UnicodeWidthChar::width`.
Display width belongs to a grapheme cluster, not to a single code point, so
wrapping goes wrong for emoji made of more than one code point.
A comment in that function already says it "may be off by 1 for VS16/ZWJ
sequences".
The real error is larger than that, and it goes both ways.

Measured with `Formatter::with_width(10).format_terminal(..)`, taking each
output line's width from `jp_term::ansi::visual_width`:

| Input                | Lines                        | Widths        |
| -------------------- | ---------------------------- | ------------- |
| `❤️ ❤️ ❤️ ❤️ ❤️ ❤️`  | `❤️ ❤️ ❤️ ❤️ ❤️` / `❤️`      | **14** / 2    |
| `a 👨‍👩‍👧 b c d e f g h` | `a 👨‍👩‍👧 b` / `c d e f g` / `h` | **6** / 9 / 1 |

- **VS16** (`U+2764 U+FE0F`): shown 2 columns wide, counted as 1.
  Lines run past the wrap width, and the terminal then wraps them a second time.
- **ZWJ sequences** (👨‍👩‍👧): shown 2 columns wide, counted as 6, the sum of
  the parts.
  Lines break early.

Background fills (reasoning shading, `line_fill`) take their end column from the
same counter, so they stop in the wrong place on these lines too.

Tables are not affected: they measure whole cells with `visual_width`.

## Fix

The per-character counting exists because measuring the whole wrap buffer on
every character is O(n²) per line.
Measuring one grapheme cluster at a time (`unicode-segmentation`, already used
in `table.rs`) gives cluster-correct widths and stays O(n).
One catch: a cluster can arrive split across two `output()` calls, and streamed
text is written in chunks.

T-0fk64t3 tracks which width function `jp_term` will standardize on.
Use that one, rather than adding a third way to measure.

- [ ] Reproduction tests for the two cases above, asserting exact output
- [ ] Count column width per grapheme cluster in `TerminalWriter::output`
- [ ] Remove the "may be off by 1" comment
