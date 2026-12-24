# Style the syntax characters of one markdown element

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: relevant-rfd=154
- **Label**: type=enhancement

A marker can be styled apart from the text it introduces.
`heading_marker.h1` to `h6`, `bullet_marker`, `ordered_marker`,
`blockquote.marker`, and `task_checkbox.*` are elements of their own ([RFD
084]), and a marker whose `fg` or `intensity` is `inherit` takes that attribute
from its text.

The syntax characters of a span cannot be styled individually.
The `**` of strong text, the backticks of inline code, code fences, and the
brackets of a link share one `delimiter` element, so `delimiter.fg` colors all
of them or none.

## Proposal

- [ ] Add a `delimiter` style to every element written between delimiters:
      `strong`, `emph`, `underline`, `strikethrough`, `inline_code`,
      `code_block`, and `link`.
      Any attribute left unset falls back to
      `style.markdown.elements.delimiter`, matching current behavior.

For example:

```toml
# Color backticks yellow; leave all other syntax characters unchanged.
[style.markdown.elements.inline_code.delimiter]
fg = "yellow"
```

## Themes

Under [RFD 154] a named theme colors neither markers nor syntax characters.
Both stay dim.
Some theme files do define them.
`gruvbox-dark` has a color for the punctuation of headings, bold and italic
text, inline code, quotes, and list items, each a darker shade of the color of
the text beside it.

Markers are already elements, and with these keys each pair of delimiters
becomes one too, so a theme can style them in its layer without a new mechanism.

## Open questions

- **Whether a theme colors markers and delimiters** whenever it defines them, or
  only when opted in via a config key.
  Opt-in behavior preserves the current appearance under a theme and decouples
  the shipping order of this ticket and T-2473p7w.
- **What `inherit` means on a per-element delimiter.** On `delimiter` it is the
  text around the span, since delimiters are written outside the style of the
  text they mark.
  On a marker, `inherit` is the text it introduces.

## Notes

- Math delimiters (`$`, `$$`) are written in the style of `math`.
- The per-element keys do not depend on RFD 154.

[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
