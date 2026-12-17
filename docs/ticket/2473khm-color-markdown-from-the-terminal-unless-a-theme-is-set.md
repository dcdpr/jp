# Color markdown from the terminal unless a theme is set

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=feature

Phase 1 of the decision drafted as D72.

Markdown takes the colors of code, inline code, and quoted text from
`style.markdown.theme`, which defaults to `auto`: gruvbox-light or gruvbox-dark
by the terminal's light or dark scheme, and gruvbox-dark when the terminal does
not answer.
A terminal set to any other scheme gets gruvbox's code colors.

With no theme named, markdown follows the terminal: a color is an entry of its
16-color palette, and a shaded area is a tint of the background it reports.
A theme for code blocks becomes a setting of the code block element.

```toml
[style.markdown.elements.code_block]
theme = "gruvbox-dark"
# or
theme = { light = "gruvbox-light", dark = "gruvbox-dark" }
```

- [ ] Add `style.markdown.elements.code_block.theme`, a theme name or a table of
      a `light` and a `dark` name.
      Unset is `ansi`.
      A table selects by `TerminalPalette::is_light`, and is `ansi` when the
      terminal reports no colors.
- [ ] Remove `style.markdown.theme`, `theme_light`, and `theme_dark`.
      A stored conversation drops them when it is read, and they are not carried
      over to the new key: nearly every stored value is the default of its time.
- [ ] Replace `jp_cli::format::markdown::theme_name`, which the chat renderer,
      `ToolRenderer`, and plugin output call.
- [ ] Default `jp_md`'s `Formatter` to `ansi`.
      It is gruvbox-dark today (`theme::resolve(None)`), which the ticket
      plugin's tool preview shows.
- [ ] Make inline code and quoted text ordinary elements: `jp_md::preset` stops
      deriving their colors from the code theme (`theme_code_fg`,
      `theme_blockquote_fg`).
      Neither has a color of its own.
      The code block label keeps the color it takes from the code block's theme.
- [ ] Give inline code palette entry 3 (yellow) where nothing else marks it:
      shown `rendered`, with no shade to draw.
- [ ] Shade code from the terminal: with no named theme, the background of a
      code block and of inline code is the terminal's background moved 10%
      toward its foreground, and absent when the terminal reports none.
      On a terminal without 24-bit color the shade is taken within the palette,
      as table stripes are.
      Under a named theme, a code block keeps the theme's background.
- [ ] Update `jp config show --themes` and the doc comments that name the
      removed keys.

## Notes

- `jp_md` already receives the terminal's background
  (`Formatter::terminal_background`, added for table stripes).
- Under `ansi` a rendered code block keeps its fences today, because the theme
  has no background.
  With a shade from the terminal it is drawn as a shaded block, and keeps its
  fences only when the terminal reports no colors.
- This is a breaking change: a config file that names a removed key is handled
  as any unknown key is.
