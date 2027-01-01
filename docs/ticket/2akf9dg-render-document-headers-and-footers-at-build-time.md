# Render document headers and footers at build time

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=139
- **Label**: type=task
- **Parent**: T-2akerpx

Six components render build-time metadata with no interactivity beyond plain
links: `DocLabels` (on document pages), `TicketChildren`, `WikiChildren`,
`DocCrumbs`, `DocReferences`, and `DocLinkColors` (which adds tooltips and
status classes to document links after page load).

Render all six directly as HTML inside `md-html-node` at build time.
Most document pages then become a single static HTML block, reserving the `Part`
split in `md-html-node` only for components mounted in document prose.

Depends on document metadata from T-2akf9df.

## Open questions

- **Dev-server invalidation.** Rendering child lists and references into page
  HTML means a page depends on other documents (for example, a ticket page
  displays its children's titles).
  Data loader `watch` lists handle invalidation now; routed pages must register
  those dependencies via `env.includes` so VitePress rebuilds them on change.

- **Index-page `DocLabels`.** On index pages, `DocLabels` filters rows
  interactively and remains a client component until index pages move in
  T-2akfan6.

- [ ] Render labels, children, and parent breadcrumbs in the document header

- [ ] Render references and backlinks below document content

- [ ] Emit link tooltips and status classes directly on anchor tags

- [ ] Remove the six Vue components from document pages
