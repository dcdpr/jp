# Fit table columns to their longest word before splitting one

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: type=enhancement

When a table is wider than the terminal, `fit_columns`
(`crates/jp_md/src/table.rs`) shares the width out max-min fair: a column at or
below an equal share keeps its natural width, and the rest split what is left.
It never considers the longest word a column has to show, so a column can end up
one character narrower than a word in it, and the word is hard-broken while
another column has width to spare.

Example, at 60 columns inside a list item:

```text
┌─────────────────────────────────────┬──────────────────┐
│ Event                               │ Runs on conflict │
├─────────────────────────────────────┼──────────────────┤
│  pull_request                       │ no               │
│ (https://docs.github.com/en/actions │                  │
│ )                                   │                  │
```

The first column gets 35, and its URL is 36.
The second column keeps 16 for `Runs on conflict`, though its longest word,
`conflict`, needs only 8.

Lay columns out the way browsers lay out auto-width tables: a column's minimum
is its longest unbreakable word.
When the minimums of all columns fit the budget, no column is narrowed below its
minimum, and a column above its minimum gives up width to one below it, so the
short column wraps between words instead of the long one splitting a word.
When the minimums don't fit, keep the current distribution.

The cost is that a short column, such as a header, wraps onto two lines where it
fits on one today.
Wrapping between words is still preferable to splitting a word.

- [ ] Measure each column's longest unbreakable word alongside its natural width
- [ ] Raise narrowed columns to their minimum, taking the width from columns
      above theirs
- [ ] Fall back to the current max-min fair layout when the minimums exceed the
      budget
- [ ] Test: the example above keeps the URL whole and wraps `Runs on conflict`
- [ ] Test: a table whose minimums exceed the budget renders as it does today
