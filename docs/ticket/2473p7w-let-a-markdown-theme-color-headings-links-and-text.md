# Let a markdown theme color headings, links, and text

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: relevant-rfd=154
- **Label**: type=feature
- **Parent**: T-249t3mx

Phase 2 of [RFD 154].
Depends on T-2473khm.

Currently, naming a theme recolors only code, inline code, and quoted text.
Prose, headings, and links stay unchanged, so the theme has little visible
effect.

`style.markdown.elements.theme` names a theme for all of markdown, and a new
`style.markdown.elements.text` element styles body text.

```toml
[style.markdown.elements]
theme = "gruvbox-dark"

# Bold text inherits the surrounding text color.
[style.markdown.elements.strong]
fg = "inherit"
```

- [ ] Add `style.markdown.elements.theme`, accepting the same string and table
      formats as `code_block.theme`.
      An unset `code_block.theme` follows it.
- [ ] Add the `text` element: the style every other element is drawn on.
      When unset, prose stays in the default terminal foreground.
- [ ] Add the theme as a layer in `jp_md::preset::sheet`, above the presets and
      below the caller's stylesheet.
      It sets the foreground of `text`, `heading.h1` to `h6`, `strong`, `emph`,
      `inline_code`, `blockquote.body`, and `link.label` from the theme color
      for each, and leaves any element not defined by the theme at its preset
      style.
- [ ] Under a named theme, give inline code the theme background as well,
      matching current behavior.
- [ ] Leave markers, syntax characters, table stripes, and the reasoning
      background alone, because a theme does not color them.
      T-247hyq7 asks whether it should color the first two.
- [ ] Test the order of the three layers, a theme with no heading color, and `fg
      = "inherit"` over a theme: in `## A **heading**`, `strong.fg = "inherit"`
      keeps the heading color.

## Notes

- Extract theme-color reading into its own function, separate from applying
  colors to the stylesheet, so chrome can read the same colors (T-247hyq6).
- A theme defines one heading color, so `h1` through `h3` lose their distinct
  colors when a theme is active.
- `gruvbox-dark` colors bold text orange and italic text red.
- Coverage differs between themes.
  A search of the theme sources found a heading color in gruvbox, OneHalf,
  Dracula, and TwoDark, and none in Nord or GitHub; the search may be
  incomplete.

[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
