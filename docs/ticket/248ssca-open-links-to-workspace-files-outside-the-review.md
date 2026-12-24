# Open links to workspace files outside the review

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=116
- **Label**: relevant-rfd=140
- **Label**: type=enhancement

A link in a reviewed file that points to a workspace file outside the review
(for example, `../wiki/0s0f1jt-rustqual-rules.md#complexity`) cannot be
followed.
The UI displays a notice that the file "is not one of this review's files"
(`write::open`).

The reviewer should be able to open the linked file.
When the workspace has a `jp-vite` site, the link corresponds to the page the
site renders for that file.
Options:

- **Link to the site.** The review server learns the site's address (via a
  plugin option, or `jp vite serve` advertising it like the review server
  advertises its own) and opens `<site>/<path without .md>` in a new tab.
- **Show the source.** RFD 128's source explorer (`/source/?path=...`) shows any
  workspace file, and needs the same address.
- **Add it to the review** on request, read-only, so the page renders it.

Hosting the review UI inside the site (T-1r71cfg) solves this automatically;
this ticket covers the standalone review UI in the meantime.
