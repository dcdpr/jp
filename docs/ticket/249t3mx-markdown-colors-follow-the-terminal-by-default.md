# Markdown Colors Follow the Terminal by Default

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-17
- **Label**: tracking-rfd=154
- **Label**: type=tracking

Tracking ticket for [RFD 154].

## Implementation plan

- [ ] **Add terminal-following default and code theme**: Adds `code_block.theme`
      (string or light/dark table) and removes `style.markdown.theme`,
      `theme_light`, and `theme_dark`.
      An unset code theme resolves to `ansi`, and a table resolves from the
      terminal's reported colors.
      Inline code and quoted text become ordinary elements with the new
      defaults, and code blocks and inline code are shaded from the terminal's
      reported background.
      Can be merged on its own.
- [ ] **Add the markdown theme layer**: Adds `elements.theme` and the new `text`
      root element.
      The named theme becomes the middle layer of the stylesheet, between the
      display-mode preset and the user's `style.markdown.elements.*` overrides.
      Depends on Phase 1.

[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
