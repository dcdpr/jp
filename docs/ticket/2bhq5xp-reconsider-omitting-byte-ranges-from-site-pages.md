# Reconsider omitting byte ranges from site pages

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-31
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=124
- **Label**: type=question
- **Parent**: T-1r71cfg

The documentation site renders its pages with `md-html` without the `<span
data-s data-e>` wrappers that carry each text run's source byte range
(`Options::omit_ranges`, set by the VitePress hook).
The review UI renders the same documents with them.
This ticket records why the site omits them, the first bug that caused, and when
to turn them back on.

## Why the site omits them

Decided on 2026-12-29 in T-2ahq9z4.
Nothing on the site reads the ranges, and they double the HTML: over all RFDs,
tickets, and wiki pages, 27.9 MB with ranges against 15.6 MB without
(markdown-it wrote 13.2 MB).
With ranges, a static build's output grew by about a third (72,016 KiB to 97,600
KiB, measured in T-25sh4wz).

## What it costs

`md-html` has two output shapes, and code that reads its HTML can depend on one
of them without anyone noticing, because the tests and the review UI use the
other.

The first bug of this kind, found in review of PR #1546: `md-html-node` read the
line of a link from the `data-s` attribute of the link's text, for VitePress's
dead-link report.
With ranges omitted, every routed link lost its line, so a dead link was
reported with its file and URL only.
Every test that asserted a line rendered with ranges, so none failed.
Fixed by rendering a page that has links a second time, with ranges, to read the
lines.

That fix is itself a cost of the decision: pages with links are rendered twice.

## When to turn them on

Turn the ranges on for the site, by no longer setting `omit_ranges` in the hook,
when a second bug is traced to the two shapes differing.
One renderer output on every page is then worth more than the bytes.

Reasons that would also settle it, without a bug:

- A site feature needs the ranges: linking to a passage, editing a section in
  place, or showing review comments on the page.
- T-1r71cfg hosts the review UI in the site, where the same document would
  otherwise be rendered both ways.

- [ ] Decide after the next bug caused by the two output shapes, or when a site
      feature needs the ranges
- [ ] If turned on: remove the second render in `md-html-node`'s `page::render`
