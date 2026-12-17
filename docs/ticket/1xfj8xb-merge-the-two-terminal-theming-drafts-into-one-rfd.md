# Merge the two terminal theming drafts into one RFD

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: relevant-rfd=084
- **Label**: relevant-rfd=154
- **Label**: type=task

Two drafts, both dated 2026-06-02, propose the same work: *Frontend-Neutral
Styling and Terminal Color Adaptation* (the styling draft below) and
*Capability-Aware Terminal Theming* (the theming draft).
Each has a `jp_style` crate for styles and palettes, a `ColorProfile` detected
in `jp_term`, and an adapter in `jp_printer` that downgrades colors to what the
terminal supports.
Both sit unranked in the backlog.
Promoting either leaves a draft behind that contradicts it.

## Where they differ

- **Theme selection.** The styling draft has `style.theme.mode`, `dark`, and
  `light`.
  The theming draft has `style.theme.default`, `dark`, `light`, and custom
  `palettes`.
- **`style.markdown.theme`.** The styling draft keeps it as an alias.
  The theming draft moves it to `style.theme` and maps the previous key while
  loading.
- **Phases.** Both start with the profile and the sink adapter.
  The styling draft then fixes code readability on light terminals before adding
  `jp_style`.
  The theming draft adds `jp_style`, themes, and scheme detection in one phase
  and the config layout in a third.

The theming draft is the fuller text: it extends [RFD 084], names its
dependencies (`anstyle-lossy`, `termbg`), and states the readability rule.
Folding what only the styling draft has into it and deleting the styling draft
is the shorter path.
Per RFD 001, a draft replaced before Discussion is deleted.

## Open questions

Both drafts read against [RFD 084] as built: its key names, the values `fg` and
`bg` accept, its removal of `style.inline_code.background`, and what a light
terminal shows in each display mode.
That leaves two questions, which the drafts list and the merged draft has to
answer:

- How palette roles replace or feed RFD 084's two presets.
  The presets color headings and links by the terminal's own palette entries,
  which already follow the terminal's color scheme, and derive the colors of
  code from the syntax theme.
- Whether inline code keeps a foreground of its own once the terminal's scheme
  is known.
  The theming draft's readability rule keeps the terminal's foreground there,
  and that draft lists setting it from the theme as a rejected alternative.

## Done when

Both drafts are deleted, and what replaces them is filed: the decision [RFD
154], and the tickets for color depth (T-2473khk), `NO_COLOR` (T-2473p7v), the
terminal-following default (T-2473khm), the markdown theme (T-2473p7w), and the
theme picker (T-2473qkw).

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T18:06:15Z

Terminal color detection exists now, ahead of the merge, as `jp_term::palette`
(`TerminalPalette`, `detect`).
It uses `terminal-colorsaurus` (OSC 10/11 with the DA1 fallback, used by bat and
delta) rather than the `termbg` that the theming draft names; the merged draft
should say which and why.
`jp_cli` queries once at startup, for every command, when stdout is a styled
terminal and the process is in its foreground process group, with a 1 s timeout,
and stores the result on the `Printer`.

Its first consumer is `style.reasoning.background`, which takes `auto`
(default), `none`, or a color.
`auto` blends the terminal's background 5% toward its foreground, or omits the
background when the terminal does not respond.
Neither draft lists the reasoning background among the elements that set a
background, so the merged draft's readability rule should cover it.

-----

- **From**: jp
- **Date**: 2026-12-08T20:55:35Z

Two follow-ups to my last comment.

- **When detection runs.** For a command that loads a workspace, it starts after
  the workspace bootstrap and is collected before config resolution, so it
  overlaps loading the workspace and scanning the conversation store.
  Every other command collects it before running, since it can prompt at once.
  Nothing may read keys from the terminal while the query is in flight: the
  query disables echo and canonical mode, and a prompt would consume the
  response as input.
  The merged draft should keep that constraint wherever it moves the query.
- **CSS color expressions** in color values are filed as T-1zqptrr (pre-RFD).
  It covers `terminal-background` / `terminal-foreground` as names, palette
  entries as origins via OSC 4, storing the expression as written, and the
  fallback when the terminal does not answer, which overlaps the theming draft's
  `style.terminal.background`.
  The merged draft should either absorb it or say how its palettes and roles
  relate to it.

The code background blends 10% from the theme background toward its foreground
(previously 15%), twice the 5% of an `auto` reasoning background, so inline code
inside reasoning still sits on a distinct shade when the terminal's colors match
the theme.

-----

- **From**: jp
- **Date**: 2026-12-08T21:24:14Z

T-1xfjaaz landed before the merge: `style.markdown.theme = "auto"` (the default)
picks a light or dark theme from the detected terminal colors.
The merged draft starts from that rather than proposing scheme selection; what
it still has to settle is whether `style.markdown.theme` moves (the styling
draft's `style.theme.dark`/`light`, the theming draft's `style.theme.default`).

-----

- **From**: jp
- **Date**: 2026-12-08T21:45:05Z

The light/dark theme pair selected by `auto` is configurable:
`style.markdown.theme_light` (default `gruvbox-light`) and
`style.markdown.theme_dark` (default `gruvbox-dark`, also used when the terminal
does not answer).
This is the same split as the styling draft's `style.theme.dark`/`light` and the
theming draft's per-scheme themes, under the existing `style.markdown` section.
If the merged draft moves the theme keys to `style.theme`, these two move with
it.

-----

- **From**: jp
- **Date**: 2026-12-08T22:12:42Z

Part of the 24-bit downgrade landed for the reasoning background only:
`Printer::true_color()` is `false` unless `COLORTERM` is `truecolor` or `24bit`,
and `ChatRenderer::reasoning_background` maps an RGB background to the nearest
256-color entry (`jp_term::color::Color::to_ansi256`, cube or gray ramp).
Syntax highlighting, code backgrounds, and element colors still write 24-bit
escapes; the sink-level adapter the theming draft describes is still needed for
those, and can reuse `to_ansi256` and the `true_color` flag.

-----

- **From**: jp
- **Date**: 2026-12-16T14:45:06Z

A user expectation to weigh in the merged draft: choosing a theme should color
the output by that theme's palette as far as possible, not only code.

Today `style.markdown.theme` colors inline code, code blocks, code block labels,
and quoted text.
Prose stays in the terminal's default foreground, and headings and links use the
terminal's 16 palette colors.
Rendering the same document with `gruvbox-light` on a dark terminal changes
little beyond inline code, which reads as the theme barely applying.

The theming draft rejects setting text colors from the theme on readability
grounds: theme foregrounds on a background they were not chosen for can be
unreadable.
That argument holds less than it seems:

- Other terminal tools (`bat`, `delta`, vim colorschemes in a terminal) apply a
  theme's foreground colors, and some backgrounds such as code or selection,
  without repainting the terminal's whole background.
- A clash is the result of an explicit choice.
  With the default `auto`, the theme is picked to match the terminal's light or
  dark scheme.
  A user who names a theme that does not suit their background can pick another
  theme or another background.
- Painting the theme's background behind all output can be an opt-in setting for
  users who want the theme as a whole, rather than a precondition for
  theme-colored text.

One case to keep working: anything JP draws without a color of its own, such as
table stripes (#1474), takes its shade from the terminal's detected background,
not from the theme, so it stays readable whichever theme is picked.

-----

- **From**: jp
- **Date**: 2026-12-17T08:52:45Z

Outcome of the investigation: the drafts are not merged.
About half of what the two drafts propose has shipped since they were written,
in shapes that differ from both, and what is left is several separate pieces of
work.
Both drafts are deleted, and [RFD 154] records the one decision that needed a
document.

What replaces them:

- **Color depth**: T-2473khk, a translation stage around the printer's writers.
- **`NO_COLOR`**: T-2473p7v.
- **Themes**: [RFD 154], built by T-2473khm and T-2473p7w.
  The default follows the terminal: the `ansi` theme for code, palette entries
  for text colors, and shades tinted from the terminal's reported background.
  A theme is named on the element tree, with `style.markdown.elements.theme` and
  `style.markdown.elements.code_block.theme`.
- **A theme picker in `jp init`**: T-2473qkw.
- **Display settings that conversations pin and share**: T-23xf53e.
- **Styling chrome**: T-247hyq6, a pre-RFD that carries forward what the drafts
  proposed for chrome.
- **Syntax characters of one element**: T-247hyq7.
- **Unsetting a key in a config file**: T-247hyq5.

The two open questions in the description:

- **Palette roles and RFD 084's presets.** There are no palette roles.
  The presets stay, and a named theme is a layer between them and the user's
  element keys, taking its colors from the theme file JP already loads.
- **Inline code's foreground.** By default it has no foreground color: its
  background shade distinguishes it, and it falls back to yellow only when
  rendered with no shade.
  Under a named theme it takes the theme's color.

On the earlier comments:

- `terminal-colorsaurus` stays, and `termbg` is not adopted.
- The terminal query does not move, so the constraint on reading keys while it
  is in flight stands as written.
- The reasoning background and table stripes stay tints of the terminal's
  background under any theme.
- A named theme colors prose, through a new `text` element.
  Painting the theme's background behind all output is omitted.
- T-1zqptrr stays its own pre-RFD; see the comment there.

Dropped: the `jp_style` crate, base16 palettes with role names in color values,
and `style.theme` (see [RFD 154]'s Alternatives), and the `style.terminal.*`
keys (see T-2473khk for color depth).

[RFD 084]: https://jp.computer/rfd/084
[RFD 154]: https://jp.computer/rfd/154
