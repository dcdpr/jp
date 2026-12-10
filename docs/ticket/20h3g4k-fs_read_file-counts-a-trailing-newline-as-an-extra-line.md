# fs_read_file counts a trailing newline as an extra line

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-10
- **Label**: domain=tooling
- **Label**: type=bug

`fs_read_file` (`.config/jp/tools/src/fs/read_file.rs`) computes the line count
in two different ways:

- `count` comes from `contents.split('\n')`, so a file ending in `\n` has an
  empty last segment.
  For `"l1\n…l10\n"` that is 11.
- `resolve_range` checks `start_line` against `contents.lines().count()`, which
  is 10.

The result on a ten-line file with a trailing newline:

- Reading through line 10 prints `... (truncated after line #10) ...`,
  suggesting more content.
- Asking for line 11 is refused with "`start_line` is greater than the number of
  lines in the file (11).", which rejects line 11 while claiming the file has 11
  lines.
- A full read prints an empty `11: ` line.

This predates the `ranges` parameter (PR #1450) and applies to both the
single-range and `ranges` forms, which share `resolve_range`.

Count lines once, without the empty segment after a final `\n`, and use that
count for the `start_line` check, its error message, the truncation marker, and
the rendered lines.

- [ ] One line count shared by validation, the error message, the truncation
      marker, and rendering
- [ ] An empty file still reads without error
- [ ] `test_fs_read_file` and `pads_line_numbers_to_the_widest_across_ranges`
      updated to the new output
- [ ] A test that reading through the last line prints no truncation marker
