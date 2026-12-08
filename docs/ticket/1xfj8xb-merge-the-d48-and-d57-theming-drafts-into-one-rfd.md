# Merge the D48 and D57 theming drafts into one RFD

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: relevant-rfd=084
- **Label**: type=task

D48 (Frontend-Neutral Styling and Terminal Color Adaptation) and D57
(Capability-Aware Terminal Theming) are both dated 2026-06-02 and propose the
same work: a `jp_style` crate for styles and palettes, a `ColorProfile` detected
in `jp_term`, and an adapter in `jp_printer` that downgrades colors to what the
terminal supports.
Both sit unranked in the backlog.
Promoting either leaves a draft behind that contradicts it.

## Where they differ

- **Theme selection.** D48 has `style.theme.mode`, `dark`, and `light`.
  D57 has `style.theme.default`, `dark`, `light`, and custom `palettes`.
- **`style.markdown.theme`.** D48 keeps it as an alias.
  D57 moves it to `style.theme` and maps the previous key while loading.
- **Phases.** Both start with the profile and the sink adapter.
  D48 then fixes code readability on light terminals before adding `jp_style`.
  D57 adds `jp_style`, themes, and scheme detection in one phase and the config
  layout in a third.

D57 is the fuller text: it extends [RFD 084], names its dependencies
(`anstyle-lossy`, `termbg`), and states the readability rule.
Folding what only D48 has into D57 and deleting D48 is the shorter path.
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
  D57's readability rule keeps the terminal's foreground there, and D57 lists
  setting it from the theme as a rejected alternative.

## Done when

One draft remains, it answers both questions, and the other is deleted.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T18:06:15Z

Terminal color detection exists now, ahead of the merge, as `jp_term::palette`
(`TerminalPalette`, `detect`).
It uses `terminal-colorsaurus` (OSC 10/11 with the DA1 fallback, used by bat and
delta) rather than the `termbg` that D57 names; the merged draft should say
which and why.
`jp_cli` asks once at startup, only for `jp query` and `jp conversation print`,
only when stdout is a styled terminal, with a 100 ms timeout, and puts the
result on the `Printer`.

Its first consumer is `style.reasoning.background`, which takes `auto`
(default), `none`, or a color.
`auto` is the terminal's background moved 10% toward its foreground, and no
background when the terminal does not answer.
Neither D48 nor D57 lists the reasoning background among the elements that set a
background, so the merged draft's readability rule should cover it.

-----

- **From**: jp
- **Date**: 2026-12-08T20:55:35Z

Two follow-ups to my last comment.

- **Detection runs for every command**, not only `jp query` and `jp conversation
  print`.
  For a command that loads a workspace, it starts after the workspace bootstrap
  and is collected before config resolution, so it overlaps loading the
  workspace and scanning the conversation store.
  Every other command collects it before running, since it can prompt at once.
  Nothing may read keys from the terminal while the query is out: the query
  turns off echo and line editing, and a prompt would take the answer as input.
  The merged draft should keep that constraint wherever it moves the query.
- **CSS color expressions** in color values are filed as T-1zqptrr (pre-RFD).
  It covers `terminal-background` / `terminal-foreground` as names, palette
  entries as origins via OSC 4, storing the expression as written, and the
  fallback when the terminal does not answer, which overlaps D57's
  `style.terminal.background`.
  The merged draft should either absorb it or say how its palettes and roles
  relate to it.

The defaults also changed: the code background moves 10% from the theme
background toward its foreground (was 15%), and an `auto` reasoning background
moves 5% from the terminal's, so inline code inside reasoning still sits on a
different shade when the terminal's colors match the theme.

-----

- **From**: jp
- **Date**: 2026-12-08T21:24:14Z

T-1xfjaaz landed before the merge: `style.markdown.theme = "auto"` (the default)
picks `gruvbox-light` or `gruvbox-dark` from the detected terminal colors.
The merged draft starts from that rather than proposing scheme selection: what
it still has to settle is how a user names their own light/dark pair (D48's
`style.theme.dark`/`light`, D57's `style.theme.default`), and whether
`style.markdown.theme` moves.

-----

- **From**: jp
- **Date**: 2026-12-08T21:45:05Z

The light/dark pair `auto` picks is configurable now:
`style.markdown.theme_light` (default `gruvbox-light`) and
`style.markdown.theme_dark` (default `gruvbox-dark`, also used when the terminal
does not answer).
This is the same split as D48's `style.theme.dark`/`light` and D57's per-scheme
themes, under the existing `style.markdown` section.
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
escapes; the sink-level adapter D57 describes is still needed for those, and can
reuse `to_ansi256` and the `true_color` flag.

[RFD 084]: https://jp.computer/rfd/084
