# Markdown tables drop the column alignment the pretty table honours

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_term
- **Label**: type=bug

## What happens

`jp conversation ls` builds its header and rows with explicit alignment:

```rust
row.add_cell(Cell::new(messages_fmt).set_alignment(CellAlignment::Right));
row.add_cell(Cell::new(last_message_at_fmt).set_alignment(CellAlignment::Right));
...
header.add_cell(Cell::new(TITLE_HEADER).set_alignment(CellAlignment::Left));
```

`jp_term::table::list` passes those cells to `comfy_table`, which honours them,
so the pretty table right-aligns `#`, `Activity`, `Expires In` and `Local`.

`jp_term::table::list_markdown` ignores every one of them.
Its separator row is unconditionally

```rust
out.push_str(&format!(" {} |", "-".repeat(*w)));
```

with no `:` marker, and `push_md_row` pads content on the right only.
So every column comes out left-aligned.

That is the **default** text format, not a corner: `OutputFormat::Text` is what
`print_table` selects whenever output is not a terminal, so `jp c ls | cat` and
anything piping JP's listings gets it.

## The intent is recorded twice

`list_markdown`'s own doc comment shows output the function cannot produce:

```text
/// | ID   | #  | Activity |
/// |------|---:|----------|
/// | abc  |  3 | 2m ago   |
```

`---:` and the right-aligned `  3 ` have never been emitted.
And `jp_md::table`, in the neighbouring crate, does exactly this correctly —
see its `pad_cell` and the `TableAlignment` arms that write `:---`, `---:` and
`:---:`.
There is a working reference implementation one crate away.

`details_markdown` has the same gap: `detail_pretty_row` right-aligns the label
column for the pretty renderer, and the markdown renderer does not.

## Why it is not a two-line fix

`comfy_table::Cell` has `set_alignment` and no getter, so `list_markdown` cannot
read back what its caller asked for.
Closing this means changing the signature — an explicit `&[CellAlignment]`, or
a JP-side row type that carries alignment alongside content — which reaches
`jp_term::table`'s public API, `jp_cli::output::print_table`, and every command
that builds a listing.

It also changes the bytes of JP's default piped output, which is a contract
under Hyrum's law even though alignment markers are only a rendering hint.

## Acceptance criteria

- A markdown listing carries `---:` for a column its caller right-aligned, and
  pads that column's cells on the left, matching what the pretty table shows.
- The same holds for `details_markdown`'s label column.
- Alignment is measured in terminal columns, like the widths already are (see
  `markdown_columns_are_measured_in_terminal_columns`), so a wide character does
  not undo it.
- Exact-output tests for a left, a right, and a centre column.
- Or, if alignment is deliberately out of scope for the markdown renderer, the
  doc example in `list_markdown` is corrected to what it emits and a sentence
  says alignment is not carried.
