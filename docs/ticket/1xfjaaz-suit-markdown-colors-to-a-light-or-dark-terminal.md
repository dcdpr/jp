# Suit markdown colors to a light or dark terminal

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: package=jp_term
- **Label**: relevant-rfd=084
- **Label**: type=feature

Markdown takes the colors of code from `style.markdown.theme`, which defaults to
`gruvbox-dark`, in both display modes.
On a light terminal that draws code blocks as dark bands and inline code as dark
spans.
They stay readable, since code sets a foreground with its background, but they
are the wrong way round for the terminal.
Quoted text takes the theme's gutter color, which is not chosen for a light
background either.

JP never asks what background the terminal has.
`jp_md::theme` holds a `DEFAULT_LIGHT` theme that nothing selects.

## What works without it

- Headings, links, and markers are colored by the terminal's own palette
  entries, so they follow its color scheme.
- Setting `style.markdown.theme` to a light theme by hand, such as
  `gruvbox-light`, gives light code colors.

## What does not

- A user on a light terminal has to know to set the theme.

## Design

The *Capability-Aware Terminal Theming* draft has the design: `COLORFGBG`, then
an OSC 11 query through `termbg`, with `style.terminal.background` to override
either and "unknown" as a supported outcome.
It also covers the related gap that JP emits 24-bit color to terminals that only
support 256 colors.

That draft is one of two covering this work, so this waits on T-1xfj8xb.
Both drafts have since been deleted: [RFD 154] replaces their theming design,
and T-2473khk covers the 24-bit gap.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T18:06:15Z

The detection half of this exists now: `jp_term::palette::detect`, carried on
the `Printer` as `terminal_palette()` (see the comment on T-1xfj8xb).
Picking a light theme from it is a small change on top.

-----

- **From**: jp
- **Date**: 2026-12-08T21:24:14Z

Done ahead of T-1xfj8xb.
`style.markdown.theme` defaults to `auto`: `style.markdown.theme_light` (default
`gruvbox-light`) when the terminal reports a background lighter than its
foreground (`TerminalPalette::is_light`), and `style.markdown.theme_dark`
(default `gruvbox-dark`) otherwise, including when the terminal does not answer.
An explicit theme name is used regardless of the terminal's color scheme; an
unset or unknown name is treated as `auto`, and an unknown light or dark theme
falls back to the gruvbox theme for that scheme (`jp_md::theme::default_name`).
Quoted text follows, since it takes the theme's gutter color.

Not covered: the 24-bit color downgrade that draft describes.
Only the reasoning background is mapped to the 256-color palette on a terminal
without 24-bit color; syntax highlighting, code backgrounds, and element colors
stay with the merged draft.

[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
