# Suit markdown colors to a light or dark terminal

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: package=jp_term
- **Label**: relevant-rfd=084
- **Label**: type=feature

Rendered markdown takes the colors of code from `style.markdown.theme`, which
defaults to `gruvbox-dark`.
On a light terminal that draws code blocks as dark bands and inline code as dark
spans.
Inline code and highlighted code stay readable, since they set a foreground with
the background, but they are the wrong way round for the terminal.
Code in a block without highlighting sets no foreground, and is dark text on a
dark band (T-1xfp2h7).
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
- In `source` display, inline code sets a background and no foreground: on a
  light terminal that is the terminal's dark text on the theme's dark
  background.

## Design

D57 has the design: `COLORFGBG`, then an OSC 11 query through `termbg`, with
`style.terminal.background` to override either and "unknown" as a supported
outcome.
It also covers the related gap that JP emits 24-bit color to terminals that only
support 256 colors.

D57 is one of two drafts covering this work, so this waits on T-1xfj8xb.
