# CSS color expressions in color config values

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: package=jp_term
- **Label**: relevant-rfd=084
- **Label**: type=pre-rfd

Every config value that takes a color (`style.reasoning.background`, the `fg`
and `bg` of `style.markdown.elements.*`) accepts a palette index, a named ANSI
color, or `#rrggbb`.
There is no way to say "this color, a little dimmer" or "halfway between the
terminal's background and its text" without computing the hex value by hand, and
a hand-picked hex value suits only one terminal theme.

The proposal is to accept CSS Color 4 expressions in those values, relative
colors and `color-mix()` included:

```toml
[style.markdown.elements.inline_code]
fg = "oklch(from #fabd2f calc(l - 0.1) c h)"
bg = "color-mix(in oklab, terminal-background, terminal-foreground 8%)"
```

`csscolorparser` parses CSS Color 4, relative colors included; its README does
not list `color-mix()`.

## Settled in discussion

- **Stored as written, resolved when rendering.** Colors live in conversation
  configs and are rewritten by `jp config set`, so the expression is stored
  verbatim.
  Resolving at load time would replace it with a hex value on the next write.
- **Terminal colors as names.** `terminal-background` and `terminal-foreground`
  stand for the colors the terminal reports (`jp_term::palette::detect`, OSC
  10/11), substituted before the expression reaches the CSS parser.
- **Palette entries as origins.** `rgb(from yellow …)` or an expression
  starting from `236` needs the entry's RGB value.
  JP asks the terminal for it (OSC 4), as it does for its foreground and
  background.
- **Bare names keep their JP meaning.** `"yellow"` is the terminal's palette
  entry 3 in every config written so far, so it keeps that meaning.
  The CSS named color needs a prefix; `css:yellow` (and `term:yellow` as an
  explicit spelling of the palette entry) is the leading option.
- **An RFD of its own.** [RFD 154], the theming decision that came out of
  T-1xfj8xb, defines no palettes or roles and does not change what a color value
  accepts.

## Open questions

- **Fallback when the terminal does not answer.** An expression naming
  `terminal-background`, or blending with alpha (terminals have no transparency,
  so `/ 50%` has to be blended into something), needs a fallback color.
  Candidates: a user-configured `style.terminal.background` (the since-deleted
  theming drafts had this key as an override for detection), or black for a dark
  scheme and white for a light one.
  The second needs the scheme, which is also unknown when the terminal does not
  answer.
- **Where the parser lives.** `jp_config` stores and validates the expression;
  resolving it needs the terminal's colors, which only the CLI has.
  Validation at load and resolution at render are probably two different
  functions in two crates.
- **Errors.** A malformed expression is a config error at load.
  An expression that is valid but cannot be resolved (it names
  `terminal-background` on a terminal that did not answer, and there is no
  fallback) needs a defined outcome: the fallback, the element's default, or no
  color.

## Done when

An RFD draft exists that answers the open questions.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-17T08:52:45Z

T-1xfj8xb ended without a merged theming draft: [RFD 154] and a set of tickets
replace the two drafts it was to merge.
For this ticket:

- **No palettes or roles.** RFD 154 adds no role names to color values, so
  `terminal-background`, `terminal-foreground`, and the prefixes above are the
  only names this has to define.
- **No `style.terminal.background`.** That key came from those drafts and is not
  being added, which leaves the fallback question with one candidate fewer.
  RFD 154 omits shaded backgrounds when the terminal reports no colors, which is
  one possible fallback for an unresolvable expression.

[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
