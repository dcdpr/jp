# Let a markdown theme color headings, links, and text

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=feature

Phase 2 of the decision drafted as D72.
Depends on T-2473khm.

Naming a theme today recolors code, inline code, and quoted text.
Prose, headings, and links stay as they are, so the theme reads as barely
applied.

`style.markdown.elements.theme` names a theme for all of markdown, and a new
`style.markdown.elements.text` element styles body text.

```toml
[style.markdown.elements]
theme = "gruvbox-dark"

# Bold text in the color of the text around it.
[style.markdown.elements.strong]
fg = "inherit"
```

- [ ] Add `style.markdown.elements.theme`, with the value shapes of
      `code_block.theme`.
      An unset `code_block.theme` follows it.
- [ ] Add the `text` element: the style every other element is drawn on.
      Unset, prose stays in the terminal's own foreground.
- [ ] Add the theme as a layer in `jp_md::preset::sheet`, above the presets and
      below the caller's stylesheet.
      It sets the foreground of `text`, `heading.h1` to `h6`, `strong`, `emph`,
      `inline_code`, `blockquote.body`, and `link.label` from the theme's color
      for each, and leaves an element the theme does not define as the preset
      has it.
- [ ] Under a named theme, give inline code the theme's background as well, as
      it has today.
- [ ] Leave markers, syntax characters, table stripes, and the reasoning
      background alone: a theme does not color them.
      T-247hyq7 asks whether it should color the first two.
- [ ] Test the order of the three layers, a theme with no heading color, and `fg
      = "inherit"` over a theme: in `## A **heading**`, `strong.fg = "inherit"`
      keeps the heading's color.

## Notes

- Read the theme's colors in a function of their own, apart from laying them
  over the stylesheet: chrome would read the same colors (T-247hyq6).
- A theme has one heading color, so `h1` to `h3` lose their separate colors
  under one.
- gruvbox-dark colors bold text orange and italic text red.
- Coverage differs between themes.
  A search of the theme sources found a heading color in gruvbox, OneHalf,
  Dracula, and TwoDark, and none in Nord or GitHub; the search may be
  incomplete.
