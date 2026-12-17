# A config file cannot unset a value an earlier layer set

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: package=jp_config
- **Label**: package=schematic
- **Label**: relevant-rfd=070
- **Label**: relevant-rfd=079
- **Label**: type=pre-rfd

A config file can set a key, or leave it out and take whatever the layers before
it say.
It has no way to say "nothing is set here" for a key an earlier layer set.

A user whose workspace config colors a heading red cannot get the default color
back from their own config file: every value they can write is a color.
Raised in the theming discussion under T-1xfj8xb, where a `theme` keyword for
color values was turned down as a fix for one field type.

## What exists

- **The command line can.** `--cfg <key>:=null` clears a field
  (`KvAssignment::is_json_null` in `jp_config::assignment`), and on a
  conversation the cleared path is recorded in the delta's `unsets` ([RFD 070]).
- **No file format can.** Layers are merged partial over partial.
  A key that is absent and a key set to `null` in a JSON or YAML file both
  become `None` on the partial, and the merge keeps the earlier layer's value
  for a `None` (`merge_setting` in `schematic::internal`).
  So a `null` in a JSON or YAML config file is accepted and changes nothing.
  Read from the merge code, not run.
- **TOML has no `null`.**
- **Some fields have a value that stands in for it**: `inherit` and `default`
  for a color ([RFD 084]), `"none"` for `style.reasoning.background`, an empty
  list with `strategy = "replace"`.
  Each is that field's own, and none means "as if no layer had set this".
- **`inherit = false`** cuts a file off from the layers before it as a whole,
  not for one key.

## Directions raised

None is chosen.

- **A list of paths in the file**, the shape `ApplyDelta::unsets` has in a
  conversation.
  It reads the same in TOML, JSON, and YAML.
- **`null` in JSON and YAML, and a keyword in TOML.** The value sits where the
  key is.
  It needs a partial that tells "not mentioned" from "cleared" for every field,
  which today's `Option` cannot (T-0kwgqkx), and two spellings for one thing.
- **Leave it to per-field values**, and add one where a field lacks it.

## Open questions

- What a cleared key resolves to: the program default, or what the layer before
  the earlier one said.
- Whether a map entry (a tool an earlier layer defined) and a list element can
  be removed the same way.
- How it orders against a file's own `extends`.
- How an unset survives layers that are combined before they are applied.
  [RFD 151] requires merging to be associative: an unset in a file that is
  merged into an `extends` tree first has to resolve as it would applied in
  order.
- Whether `JP_CFG_*` variables get it too.
- Whether files and conversations share one representation of "cleared".
  T-0kwgqkx, T-0gqh7z7, and T-1zj4qje are the conversation side of the same gap,
  and T-0fgdq7z (no opinion against empty, for collections) is a neighboring
  one.

## Done when

An RFD draft answers the open questions, or this is closed with the reason for
leaving config files as they are.

[RFD 070]: ../rfd/070-negative-config-deltas.md
[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 151]: ../rfd/151-config-merging-is-associative.md
