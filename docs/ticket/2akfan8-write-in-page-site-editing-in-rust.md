# Write in-page site editing in Rust

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=139
- **Label**: type=task
- **Parent**: T-2akerpx

Four Vue components remain after headers, index pages, and boards move to Rust:

- `TicketChecklist`: listens for checkbox toggles on ticket pages and posts
  updates to `/__ticket`.
- `WikiEditor`: edits a wiki page or single section in a modal dialog.
- `DocBreadcrumb`: stores and displays the visited-page trail in session
  storage.
- `SiteProblem`: displays preflight errors reported by `jp vite serve`.

Each component is small and runs in the browser.
Rewrite them in Rust using the mounting and bundling strategy settled by the
index pages and boards, then remove `site/jp-vite/theme/` except the stylesheet.

T-1mfrv3z requests checklist editing on RFD and wiki pages and is easiest to
implement alongside `TicketChecklist` here.

- [ ] Implement checklist editing
- [ ] Implement the wiki editor
- [ ] Implement the visited-page trail and preflight error banner
- [ ] Remove all remaining files in `site/jp-vite/theme/` except the stylesheet
