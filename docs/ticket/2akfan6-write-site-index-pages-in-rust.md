# Write site index pages in Rust

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=139
- **Label**: type=task
- **Parent**: T-2akerpx

The RFD, draft, ticket, and wiki index pages are built from `DocIndex` with four
thin wrappers (`RfdIndex`, `RfdDraftIndex`, `TicketIndex`, `WikiIndex`) and
`DocLabelFilter`.
They provide search, sorting, and status/label filtering, plus create, edit, and
archive actions on the dev server.

Rewrite these pages as browser-side Rust components following [RFD 139]
(`tachys` and `reactive_graph`, with state logic in pure functions tested
natively).

Blocked on T-1r71cfg for mounting and unmounting Rust components inside
VitePress pages, and on T-2akf9df for document metadata.

## Open questions

- **Bundle granularity.** Decide whether site components share one WebAssembly
  bundle with the review UI or build separately, weighing download size for
  opening an index page.

- **Progressive enhancement.** Static builds currently prerender index tables in
  HTML via Vue.
  A client-mounted WebAssembly component renders nothing until the bundle loads
  unless the build also emits initial HTML.

- [ ] Implement table search, sort, and URL-synced status/label filters

- [ ] Support create, edit, and archive actions on the dev server

- [ ] Remove the Vue index components

[RFD 139]: ../rfd/139-browser-uis-in-rust-with-leptos.md
