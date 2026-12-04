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
- **`style.inline_code.background`.** D48 keeps it as an alias.
  D57 maps it to the new key while loading and drops Phase 4 of [RFD 084], the
  deprecation alias.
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
`bg` accept, its phase numbers, and what a light terminal shows in each display
mode.
That leaves two questions, which the drafts list and the merged draft has to
answer:

- How palette roles replace or feed RFD 084's two presets.
  The rendered preset colors headings and links by the terminal's own palette
  entries, which already follow the terminal's color scheme, and derives the
  colors of code from the syntax theme.
- Whether rendered inline code keeps a foreground of its own once the terminal's
  scheme is known.
  D57's readability rule keeps the terminal's foreground there, and D57 lists
  setting it from the theme as a rejected alternative.

## Done when

One draft remains, it answers both questions, and the other is deleted.

[RFD 084]: https://jp.computer/rfd/084
