# Render wrapped table rows as single rows

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: type=enhancement

Tables in RFDs, tickets, and wiki pages sometimes wrap long cells onto
continuation lines so the Markdown source stays within column width limits:

```md
| `Resize { width, height }`       | Terminal resized (reserved for future |
|                                  | use)                                  |
| `Shutdown`                       | Clean shutdown request (`conversation |
|                                  | kill`)                                |
```

GFM has no continuation-row syntax, so standard renderers emit two rows (the
second with an empty first cell) and render split code spans as literal
backticks.
Both the documentation site and the review UI should merge wrapped continuation
lines into a single row with intact inline markup.

## Where it applies

RFD 027, RFD 055, and RFD 075 contain wrapped table cells that split code spans
(where T-2agz6cg found dropped rows).
Plain-text wrapped table cells are more common (for example, W-00dxyb7).

## Design question

Markdown has no explicit marker for a continuation row, so detection requires a
heuristic:

- **Empty first cell.** Misses wrapped first columns and misclassifies rows with
  an intentionally blank first cell.
- **Unbalanced backticks.** Handles only split code spans, not plain text.

`jp_md`'s table writer (`crates/jp_md/src/table.rs`) wraps body cells by leaving
the first cell empty on continuation lines and truncates headers instead, so a
header row is never a continuation.

## Placement

The merge must run in the renderer on the parsed table rather than mutating the
raw source, because joining source lines shifts all subsequent byte offsets
required by `md-html` source ranges and ticket checklist editing.
In `md-html`, continuation cells can be combined with the preceding row while
preserving original byte ranges for each text span.

T-25sh4wz showed that the documentation site and the review UI can share
`md-html` (T-1r71cfg).
Until the site switches to `md-html`, it needs the matching rule in markdown-it
as well.

- [x] Decide how to identify continuation rows
- [x] Render wrapped rows as single rows in `md-html` with source ranges intact
- [ ] Render wrapped rows the same way on the documentation site
