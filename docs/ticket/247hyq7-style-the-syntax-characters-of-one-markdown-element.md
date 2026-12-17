# Style the syntax characters of one markdown element

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=enhancement

A marker can be styled apart from the text it introduces.
`heading_marker.h1` to `h6`, `bullet_marker`, `ordered_marker`,
`blockquote.marker`, and `task_checkbox.*` are elements of their own ([RFD
084]), and a marker whose `fg` or `intensity` is `inherit` takes that of its
text.

The syntax characters of a span cannot.
The `**` of strong text, the backticks of inline code, code fences, and the
brackets of a link share one `delimiter` element, so `delimiter.fg` colors all
of them or none.

## Proposal

- [ ] Add a `delimiter` style to every element written between delimiters:
      `strong`, `emph`, `underline`, `strikethrough`, `inline_code`,
      `code_block`, and `link`.
      An attribute it leaves unset comes from
      `style.markdown.elements.delimiter`, as today.

<!-- end list -->

```toml
# Backticks in yellow, every other syntax character as it is.
[style.markdown.elements.inline_code.delimiter]
fg = "yellow"
```

## Themes

Under D72 a named theme colors neither markers nor syntax characters: they stay
dim.
Some theme files do define them. gruvbox-dark has a color for the punctuation of
headings, bold and italic text, inline code, quotes, and list items, each a
darker shade of the color of the text beside it.

Markers are elements already, and with the keys above so is each pair of
delimiters, so a theme can set them in its layer without a new mechanism.

## Open questions

- **Whether a theme colors them** whenever it defines them, or only when a key
  asks for it.
  Only when asked keeps today's look under a theme, and leaves the order in
  which this and T-2473p7w ship free.
- **What `inherit` means on a per-element delimiter.** On `delimiter` it is the
  text around the span, since delimiters are written outside the style of the
  text they mark.
  A marker's `inherit` is the text it introduces.

## Notes

- Math delimiters (`$`, `$$`) are written in the style of `math`.
- The per-element keys do not depend on D72.

[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
