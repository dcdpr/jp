# Shorten the label vocabulary in tool schemas

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: domain=tooling
- **Label**: package=jp_label
- **Label**: type=enhancement

The ticket tools' label summaries (`.jp/mcp/tools/ticket/synced.toml`) list
every `key=value` label in prose, three times over (`ticket_create`,
`ticket_edit`, `ticket_list`).
That is about 5,200 characters, roughly 1,300-1,500 tokens (estimated, not
tokenized), sent on every request while the ticket tools are enabled, which is
nearly always.

The prose exists because three keys (`due`, `relevant-rfd`, `tracking-rfd`) take
any value, so `tool-definitions/src/labels.rs` cannot emit an `enum`.
The list is not needed for correctness: `Vocabulary::resolve_against` rejects
every bad label at once and returns `Rejected.addable`, the full list of valid
labels.
The summary only saves a retry when the model guesses wrong.

- [x] Group values under their key instead of repeating it: `type (exactly one):
      bug, enhancement, ...; client: cli, macos, web`.
- [x] Let a vocabulary key describe itself instead of listing its values (e.g.
      `package`: "a workspace crate name, such as `jp_llm`"), with an option on
      the key in the label vocabulary config.
      A wrong guess still gets the full list in the rejection.
- [x] Check the rejection message names every valid label for the key, so the
      model can fix the call in one retry.
- [x] Re-run `jp ticket tools sync` and `jp wiki tools sync`, and compare the
      summary sizes before and after.

The wiki plugin renders its labels through the same code.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-16T14:57:24Z

Summary sizes, in characters, before and after (create / edit / list):

- ticket: 1529 / 1529 / 1538 (4596 total) -> 496 / 496 / 513 (1505 total)
- wiki: 155 / 155 / 217 (527 total) -> 106 / 106 / 146 (358 total)

The ticket board sets `values_hint` on `package`; the wiki vocabulary sets none,
so its saving is from grouping alone.
A closed vocabulary without hints keeps its `enum`, so it is unaffected.
