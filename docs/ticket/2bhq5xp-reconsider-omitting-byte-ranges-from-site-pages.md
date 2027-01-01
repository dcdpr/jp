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

The documentation site renders pages with `md-html` without the `<span data-s
data-e>` wrappers that carry the source byte range of each text run
(`Options::omit_ranges`, set by the VitePress hook).
The review UI renders the same documents with source byte ranges included.
This ticket records why the site omits byte ranges, the first bug caused by that
omission, and when to re-enable them.

## Why the site omits byte ranges

Decided on 2026-12-29 in T-2ahq9z4.
Nothing on the site reads the ranges, and they double the HTML: over all RFDs,
tickets, and wiki pages, 27.9 MB with ranges vs. 15.6 MB without (markdown-it
wrote 13.2 MB).
With ranges, static build output grew by about a third (72,016 KiB to 97,600
KiB, measured in T-25sh4wz).

## What omitting ranges costs

`md-html` has two output shapes, and code that reads its HTML can depend on one
shape without anyone noticing, because the tests and the review UI use the
other.

Review of PR #1546 caught the first bug of this kind.
`md-html-node` read link line numbers from the `data-s` attribute on link text
for VitePress's dead-link report.
With ranges omitted, every routed link lost its line number, so a dead link was
reported with its file and URL only.
Every test that asserted a line number rendered with ranges, so none failed.
The workaround renders any page with links a second time with ranges enabled to
recover line numbers.

That workaround adds its own cost: every page with links is rendered twice.

## When to re-enable byte ranges

Re-enable byte ranges for the site by removing `omit_ranges: true` from the hook
when a second bug is traced to the two output shapes differing.
A single HTML output shape across all pages is then worth more than the saved
bytes.

Re-enable byte ranges without waiting for another bug if either of these
happens:

- A site feature needs the ranges: linking to a passage, editing a section in
  place, or showing review comments on the page.

- T-1r71cfg hosts the review UI in the site, where the same document would
  otherwise be rendered both ways.

- [ ] Decide after the next bug caused by the two output shapes, or when a site
      feature needs the ranges

- [ ] If re-enabled, remove the second render pass in `md-html-node`
      (`page::render`)
