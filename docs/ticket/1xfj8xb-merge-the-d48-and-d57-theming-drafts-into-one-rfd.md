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
  D57 maps it to the new key while loading and drops the alias phase of [RFD
  084].
- **Phases.** Both start with the profile and the sink adapter.
  D48 then fixes inline code on light terminals before adding `jp_style`.
  D57 adds `jp_style`, themes, and scheme detection in one phase and the config
  layout in a third.

D57 is the fuller text: it extends [RFD 084], names its dependencies
(`anstyle-lossy`, `termbg`), and states the readability rule.
Folding what only D48 has into D57 and deleting D48 is the shorter path.
Per RFD 001, a draft replaced before Discussion is deleted.

## What RFD 084 changed under both

Both drafts were written against the first text of [RFD 084].
As built:

- Inline code is one element, `style.markdown.elements.inline_code`, with `bg`.
  Both drafts name `inline_code.body.bg`.
- `fg` and `bg` take a color.
  The `default` and `inherit` values that D57's value grammar and default
  stylesheet rely on are a later phase of RFD 084.
- Markdown has two built-in presets, one per `style.markdown.display` mode.
  The rendered preset names heading and link colors by palette entry and takes
  the code colors from the syntax theme.
  A stylesheet of palette roles has to say how it replaces or feeds those
  presets.
- Rendered inline code sets its foreground and background together, which is the
  readability rule for an unknown scheme.
  The unreadable inline code both drafts open with is left only in `source`
  display.
- `jp_md` decodes the palette-indexed colors of the `ansi`, `base16`, and
  `base16-256` themes, and the rendered preset uses palette entries, so not
  every color `jp_md` emits is truecolor.

## Done when

One draft remains, it reads correctly against RFD 084 as built, and the other is
deleted.

[RFD 084]: https://jp.computer/rfd/084
