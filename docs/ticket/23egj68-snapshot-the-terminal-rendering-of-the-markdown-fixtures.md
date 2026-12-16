# Snapshot the terminal rendering of the markdown fixtures

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: package=jp_md
- **Label**: type=task

The fixtures in `crates/jp_md/tests/fixtures/*.md` feed four test files (buffer
segmentation snapshots, comrak cross-validation, fuzzing, and streaming
identity), but none of them checks the terminal renderer's output.
Rendering bugs, such as an inline style reaching a list indent, a link covering
the padding around inline code, or blank lines before a block that opens a
blockquote, reach the terminal without any fixture catching them.

Add a test that renders every fixture through `Formatter::format_terminal_with`
in rendered mode, at a fixed width and terminal width, with hyperlinks on, and
snapshots the output with `insta`.
Format ANSI escape sequences visibly (`\e[4m`, `\e]8;;…\a`) so snapshot diffs
are readable with one rendered line per snapshot line.

`crates/jp_md/examples/line-prefixes.md` covers inline styles and line prefixes
in lists, blockquotes, and tables; move it into the fixtures so it is checked on
every run.
The other fixture tests will pick it up too, which adds its buffer snapshot.

- [ ] Render each fixture at a fixed width and terminal width, with hyperlinks
      on
- [ ] Snapshot the output with escapes written visibly
- [ ] Move `line-prefixes.md` into `tests/fixtures/` and accept its new
      snapshots
- [ ] Point the `render` example's documentation at the fixture's new path
