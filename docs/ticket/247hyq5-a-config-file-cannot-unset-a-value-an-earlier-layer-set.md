# A config file cannot unset a value an earlier layer set

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: package=jp_config
- **Label**: package=schematic
- **Label**: relevant-rfd=070
- **Label**: relevant-rfd=079
- **Label**: type=pre-rfd

A config file can set a key, or omit it and inherit whatever earlier layers set.
It has no way to clear a key set by an earlier layer.

A user whose workspace config colors a heading red cannot get the default color
back from their own config file, because every value they can write is a color.
This came up in the theming discussion under T-1xfj8xb, where a `theme` keyword
for color values was rejected because it solves the problem for only one field
type.

## What exists

- **The command line can.** `--cfg <key>:=null` clears a field
  (`KvAssignment::is_json_null` in `jp_config::assignment`), and on a
  conversation the cleared path is recorded in the delta `unsets` ([RFD 070]).
- **No file format can.** Layers are merged partial over partial.
  A key that is absent and a key set to `null` in a JSON or YAML file both
  become `None` on the partial, and the merge keeps the earlier layer value for
  a `None` (`merge_setting` in `schematic::internal`).
  So a `null` in a JSON or YAML config file is accepted and changes nothing.
  This was read from the merge code, not verified by running it.
- **TOML has no `null`.**
- **Some fields have a value that stands in for it**: `inherit` and `default`
  for a color ([RFD 084]), `"none"` for `style.reasoning.background`, an empty
  list with `strategy = "replace"`.
  Each is specific to that field, and none means "as if no layer had set this".
- **`inherit = false`** cuts a file off from the layers before it as a whole,
  not for one key.

## Directions raised

No direction has been chosen.

- **A list of paths in the file**, matching the shape of `ApplyDelta::unsets` in
  conversations.
  It works the same in TOML, JSON, and YAML.
- **`null` in JSON and YAML, and a keyword in TOML.** The value sits where the
  key is.
  It requires a partial type that distinguishes "omitted" from "cleared" for
  every field, which `Option` cannot represent (T-0kwgqkx), and introduces two
  spellings for the same operation.
- **Leave it to per-field values**, and add one where a field lacks it.

## Open questions

- What a cleared key resolves to: the program default, or the value from the
  layer preceding the one that set it.
- Whether a map entry (such as a tool defined by an earlier layer) and a list
  element can be removed the same way.
- How it orders against the `extends` list of a file.
- How an unset survives layers that are combined before they are applied.
  [RFD 151] requires merging to be associative, so an unset in a file merged
  into an `extends` tree must resolve identically to applying the layers in
  order.
- Whether `JP_CFG_*` environment variables support unsetting keys too.
- Whether files and conversations encode "cleared" the same way.
  T-0kwgqkx, T-0gqh7z7, and T-1zj4qje are the conversation side of the same gap,
  and T-0fgdq7z (distinguishing "no opinion" from empty for collections) is a
  related gap.

## Done when

An RFD draft answers the open questions, or this is closed with the reason for
leaving config files as they are.

[RFD 070]: ../rfd/070-negative-config-deltas.md
[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 151]: ../rfd/151-config-merging-is-associative.md
