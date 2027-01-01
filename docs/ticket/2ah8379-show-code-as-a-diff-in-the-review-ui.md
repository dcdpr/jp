# Show code as a diff in the review UI

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: client=web
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: package=jp-review-ui
- **Label**: package=md-html
- **Label**: relevant-rfd=140
- **Label**: type=feature
- **Parent**: T-2ah7rfk

The review UI was built for Markdown.
Any other file renders as plain preformatted text, without line numbers or
syntax highlighting (`md_html::render_text`), and its changes show either as
marked lines or as a unified diff that cannot be commented on.

Code needs a view like the one on GitHub: the diff against the base, line by
line, with inline comments.
Markdown files keep their rendered document view.

The diff view depends on T-2ah828r.
Syntax highlighting and line numbers do not and can be implemented first.

## Proposal

- **Diff against the base.** Opening a code file in a change set shows a
  single-column unified diff with removed lines inline.
  Unchanged sections are collapsed and can be expanded.
- **Line numbers.** Show base and current line numbers in the gutter, linked
  with the existing `#L3-L5` fragment format.
- **Syntax highlighting.** Highlight code on the server in `md-html`, which
  already tokenizes fenced code blocks with preserved byte ranges.
  Text selection, comment anchoring, and passage highlighting all rely on those
  byte ranges.
- **Commenting in the diff.** Select text, or click a line number for the whole
  line.
  A comment on a removed line anchors to the base version; a comment on any
  other line anchors to the displayed version.
  Comments expand inline below their anchored line.
- **Per-pass changes.** Viewing what a pass changed reuses the same diff view
  between two versions.
- **Explicit file-list reviews.** Code files in an explicit file-list review
  render in full, with line numbers and syntax highlighting.
- **Renamed files.** Show the old path alongside the new path, and render only
  the edited lines as changes.
- **Deleted, generated, and binary files.** Show a placeholder banner explaining
  why the diff is collapsed or unavailable.
  Deleted and generated files can be expanded on demand.
- **Mobile layout.** On narrow screens, long lines wrap and the comment sheet
  works unchanged.

Markdown files can also toggle to this view to comment on raw Markdown source.

## Overlap with the site

The source explorer (T-1b7e229) shows files with line numbers and syntax
highlighting too, and T-2aj3p8g moves it from Shiki to `md-html`.
Both need `md-html` to highlight whole files, so build that once.

- **Shared with T-2aj3p8g:** finding the grammar by file name (`justfile` has no
  extension), one span per run of the same color, and faster highlighting.
- **Different here:** the review UI needs byte ranges, which the explorer omits
  (`Options::omit_ranges`).

The benchmark in T-2aj3p8g measured every file in this repository with byte
ranges and one span per scope: about 200 KiB of HTML and 46 ms per file on
average.
That is fine for a typical file and heavy for a long one, so measure the longest
files in a real branch before building the diff view on it.

## Tasks

- [ ] Highlight whole files in `md-html`, with byte ranges, together with
      T-2aj3p8g
- [ ] Code view with line numbers
- [ ] Diff endpoint that returns lines with their numbers, versions, and
      highlighted text
- [ ] Diff view with collapsible unchanged sections
- [ ] Comments on added, unchanged, and removed lines, with browser tests
- [ ] Verify scrolling and text selection stay responsive on diffs of a few
      thousand lines
- [ ] Mobile layout
- [ ] Update RFD 140
