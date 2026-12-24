# Keep table rows on one line in piped output

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=enhancement

A `source` table copied out of JP pastes as a valid markdown table only if none
of its rows wrap.
A row wrapped over three lines pastes as three markdown rows, with the row's
text split between them.

In a terminal, wrapping is needed to fit the table to the window, and rows are
told apart by the stripes `style.markdown.elements.table.stripe` draws.
Piped or redirected output has neither constraint nor stripes: tables there are
not fitted to a width (unless `--width` is given), but
`style.markdown.table_max_column_width` (default `40`) still wraps every cell
longer than 40 columns.
That output is the one most likely to be read as markdown, by a script or a
markdown viewer, and it is the one where the rows are hardest to tell apart.

Leave cells unwrapped in output that is not a terminal, so each row stays on one
line, unless `--width` asks for a width.

- [ ] Decide whether `table_max_column_width` is ignored for non-terminal
      output, or gets a separate setting for it
- [ ] Render unwrapped rows when the formatter has no terminal width
- [ ] Test that piped `jp conversation print` output of a wide table parses back
      into the same rows
