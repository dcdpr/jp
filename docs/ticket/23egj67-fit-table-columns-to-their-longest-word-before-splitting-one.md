# Fit table columns to their longest word before splitting one

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: type=enhancement

When a table is wider than the terminal, `fit_columns`
(`crates/jp_md/src/table.rs`) distributes width using max-min fairness: columns
at or below an equal share keep their natural width, and the remaining columns
split what is left.
It ignores each column's longest unbreakable word, so a column can end up one
character narrower than a word in it, hard-breaking the word while another
column has width to spare.

Example, at 60 columns inside a list item:

```text
┌─────────────────────────────────────┬──────────────────┐
│ Event                               │ Runs on conflict │
├─────────────────────────────────────┼──────────────────┤
│  pull_request                       │ no               │
│ (https://docs.github.com/en/actions │                  │
│ )                                   │                  │
```

The first column gets 35 columns, while its URL needs 36.
The second column keeps 16 for `Runs on conflict`, though its longest word,
`conflict`, needs only 8.

Lay columns out the way browsers lay out auto-width tables: a column's minimum
is its longest unbreakable word.
When all column minimums fit within the budget, no column is narrowed below its
minimum, and columns above their minimum give up width to columns below theirs,
so the short column wraps between words instead of the long column splitting a
word.
When the minimums do not fit, keep the current max-min fair distribution.

The trade-off is that a short column, such as a multi-word header, may wrap onto
two lines instead of staying on one.
Wrapping between words is still preferable to splitting a word.

- [ ] Measure each column's longest unbreakable word alongside its natural width
- [ ] Raise narrowed columns to their minimum, taking width from columns above
      theirs
- [ ] Fall back to the max-min fair layout when the minimums exceed the budget
- [ ] Test: the example above keeps the URL whole and wraps `Runs on conflict`
- [ ] Test: a table whose minimums exceed the budget falls back to the max-min
      fair layout
