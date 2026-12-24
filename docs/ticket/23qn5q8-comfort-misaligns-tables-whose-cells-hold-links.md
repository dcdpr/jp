# comfort misaligns tables whose cells hold links

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: domain=tooling
- **Label**: package=comfort
- **Label**: type=bug

`comfort --language markdown` aligns table columns against intermediate text
rather than the final cell text, so a table whose cells contain links comes out
misaligned and a second run modifies it again.

The markdown pass in `crates/contrib/comfort/src/format.rs` (around line 151)
runs in this order:

1. `protect_reference_form_links` replaces each reference-form citation with a
   sentinel (`XCMFRTLR0000X`).
2. `canonicalize_markdown`, then `align_tables`.
3. `restore_protected_reference_links` puts the original citations back.
4. `extract_reference_links` turns inline links into reference form.

Two steps measure the wrong text:

- **First run:** `align_tables` pads the column to the inline link
  ``[`x`](https://…)``, and step 4 then replaces it with ``[`x`][a longer
  label]``, so the column no longer lines up.
- **Second run:** the citation is in reference form, so step 1 swaps it for the
  13-character sentinel, `align_tables` pads the column to the sentinel, and
  step 3 restores the long citation.
  The result is still misaligned, but a third run reproduces it, so `comfort
  --check` passes.

Seen in `crates/jp_md/tests/fixtures/line-prefixes.md`, where `just fmt` had to
run twice and left the `pull_request` row wider than the rest of its column.

Align tables last, after link extraction and citation restoration, against the
final cell text.

- [ ] Align tables after `extract_reference_links` and after citations are
      restored
- [ ] Measure cells by their final text, not by sentinels
- [ ] Test: a table cell with an inline link is aligned after one run
- [ ] Test: formatting that table twice gives the same output as formatting it
      once
