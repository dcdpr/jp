# Highlight fenced code in the review UI

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=140
- **Label**: type=enhancement

The review UI displays fenced code blocks without syntax highlighting,
regardless of language.
`md-html` writes `class="language-rs"` on the `<code>` element (`formatter.rs`),
and the UI has no syntax highlighter.

Because the UI requires byte-range attributes (`data-s`, `data-e`) on every text
span, a highlighter cannot replace the spans wholesale.
It must split each code line's span at token boundaries while preserving byte
ranges, server-side in `md-html` (for example, using `syntect`, which `jp_md`
already uses for terminal rendering).

T-1r71cfg lists syntax highlighting among the site's rendering features that the
review UI lacks, and asks whether both should share one renderer.
Adding highlighting in `md-html` moves toward a shared Rust renderer.

- [x] `md-html` splits a code block's spans by token, with a class per token
      kind, keeping byte ranges
- [x] The UI styles the token classes for light and dark
- [x] Selecting, highlighting, and seating still work inside highlighted code
      (browser tests in `tests/highlight.rs` and `tests/seat.rs`)
