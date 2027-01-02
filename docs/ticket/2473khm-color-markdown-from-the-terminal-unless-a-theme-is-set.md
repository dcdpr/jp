# Color markdown from the terminal unless a theme is set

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

Phase 1 of [RFD 154].

Markdown takes the colors of code, inline code, and quoted text from
`style.markdown.theme`, which defaults to `auto`: `gruvbox-light` or
`gruvbox-dark` based on the terminal light or dark scheme, defaulting to
`gruvbox-dark` when the terminal does not respond.
Any terminal using another color scheme still gets gruvbox code colors.

With no theme named, markdown follows the terminal: text colors use its 16-color
palette, and shaded areas tint its reported background.
A theme for code blocks becomes a setting of the code block element.

```toml
[style.markdown.elements.code_block]
theme = "gruvbox-dark"
# or
theme = { light = "gruvbox-light", dark = "gruvbox-dark" }
```

- [ ] Add `style.markdown.elements.code_block.theme`, accepting either a theme
      name or a `{ light, dark }` table.
      When unset, it resolves to `ansi`.
      A table selects a theme using `TerminalPalette::is_light`, falling back to
      `ansi` when the terminal reports no colors.
- [ ] Remove `style.markdown.theme`, `theme_light`, and `theme_dark`.
      A stored conversation drops them when read, without migrating them to the
      new key, since nearly every stored value is a historical default.
- [ ] Replace `jp_cli::format::markdown::theme_name`, which the chat renderer,
      `ToolRenderer`, and plugin output call.
- [ ] Default `jp_md`'s `Formatter` to `ansi`.
      Currently it defaults to `gruvbox-dark` (`theme::resolve(None)`), which
      the ticket plugin tool preview shows.
- [ ] Make inline code and quoted text ordinary elements: `jp_md::preset` stops
      deriving their colors from the code theme (`theme_code_fg`,
      `theme_blockquote_fg`).
      Neither has a foreground color of its own.
      The code block label keeps the color it takes from the code block theme.
- [ ] Give inline code palette entry 3 (yellow) when nothing else distinguishes
      it: `rendered` mode with no background shade.
- [ ] Shade code blocks and inline code from the terminal background: with no
      named theme, blend the reported terminal background 10% toward its
      foreground, and omit the shade when the terminal reports no background.
      On a terminal without 24-bit color, pick the shade from the 256-color
      palette, as table stripes do.
      Under a named theme, a code block keeps the theme background.
- [ ] Update `jp config show --themes` and the doc comments that name the
      removed keys.

## Notes

- `jp_md` already receives the terminal background
  (`Formatter::terminal_background`, added for table stripes).
- Under `ansi`, a rendered code block currently keeps its fences because the
  theme has no background.
  With a shade from the terminal it is drawn as a shaded block, and keeps its
  fences only when the terminal reports no colors.
- This is a breaking change.
  A config file that names a removed key is handled as an unknown key.
  Once the list of retired keys of RFD 162 exists (T-2cmtc5v and T-2cmtdsh), the
  removed keys go on it, and a config file that names one fails with an error
  that points at `code_block.theme`.

[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
