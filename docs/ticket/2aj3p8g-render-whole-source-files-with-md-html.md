# Render whole source files with md-html

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=128
- **Label**: type=enhancement

The source explorer ([RFD 128]) highlights whole source files with Shiki.
It should move onto `md-html` alongside site documents (T-2ahq9z4), but
`md-html` is not yet ready for whole-file workloads.

Benchmark across all 3,189 files in this repository using `md-html` on
2026-12-29:

| Metric                                                  | Result                                 |
| ------------------------------------------------------- | -------------------------------------- |
| HTML size                                               | 612 MiB                                |
| HTML without byte ranges, one tag per color (estimated) | ~102 MiB                               |
| Render time                                             | 148 s (compared to ~60 s for Shiki)    |
| Unhighlighted files                                     | `.mjs` files, `justfile`, a few others |

## Requirements

- **Omit byte ranges.** Done via `Options::omit_ranges`, which omits
  source-mapping `<span>` wrappers.
  On site documents this reduces HTML from 27.9 MB to 15.6 MB.

- **One span per color run.** Tokens currently nest one `<span>` per `TextMate`
  scope in the stack (`hl-source hl-rust`, then `hl-storage hl-type hl-rust`,
  and so on) so classes stay theme-independent.
  When the themes are known up front, emitting one `<span>` per contiguous color
  run cuts output size sharply.

- **Highlighting performance.** `syntect` with `fancy-regex` takes more than
  twice as long as Shiki.
  Profile where time is spent before optimizing.

- **Filename-based grammar lookup.** Code fences specify a language token,
  whereas source files have filenames and extensions.
  `mjs` and `cjs` already map to JavaScript, but extensionless files such as
  `justfile` have no lookup by exact filename.

- [x] Omit byte ranges

- [ ] Emit one span per contiguous color run

- [ ] Resolve syntax grammars by filename

- [ ] Profile syntax highlighting performance

[RFD 128]: ../rfd/128-workspace-source-explorer-in-jp-vite.md
