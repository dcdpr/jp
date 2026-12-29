# Move interactive site components to Rust

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=116
- **Label**: relevant-rfd=139
- **Label**: type=tracking

Documentation site text is rendered in Rust (T-2ahq9z4), while interactive
behavior still lives in JavaScript: 18 Vue components in `site/jp-vite/theme/`,
five data loaders in `site/jp-vite/loaders/`, and five write endpoints in
`site/jp-vite/middleware.mjs`.
This tracking ticket moves those pieces to Rust incrementally so site logic is
maintained in one language alongside the rest of JP.

VitePress remains responsible for the dev server, production build, page chrome
(top bar, sidebar, outline, search, theme toggle, home layout), and client-side
routing.

## Two categories of work

- **Build-time rendering.** Static metadata that needs no client-side
  interaction can render directly to HTML during the build: label chips, ticket
  child lists, and status-colored document links.
  `md-html-node` already runs during the build and only needs document metadata
  passed in.
- **Browser interactivity.** Filtering, sorting, drag-and-drop reordering, and
  in-page editing run in the browser.
  On static builds, that code compiles from Rust to WebAssembly as decided in
  [RFD 139] for the review UI.
  T-1r71cfg settles how a Rust WebAssembly component mounts inside a VitePress
  page first.

## Order

1. T-2akf9df: build document metadata in Rust (consumed by all subsequent
   tickets).
2. T-2akf9dg: render document headers and footers at build time (no browser code
   needed).
3. T-2akfan5: serve dev-server write endpoints from `jp vite serve` (independent
   of UI components).
4. T-2akfan6, T-2akfan7, and T-2akfan8: move browser components to Rust once
   T-1r71cfg settles component mounting.

## Components

| Area            | Components                                                                            | Behavior                                                          |
| --------------- | ------------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| Document header | `DocLabels`, `TicketChildren`, `WikiChildren`                                         | Static rendering from loader data                                 |
| Page chrome     | `DocCrumbs`, `DocReferences`, `DocLinkColors`                                         | Static rendering from loader data                                 |
| Page chrome     | `DocBreadcrumb`, `SiteProblem`                                                        | Visited-page trail (session storage) and preflight problem banner |
| Index pages     | `DocIndex`, `RfdIndex`, `RfdDraftIndex`, `TicketIndex`, `WikiIndex`, `DocLabelFilter` | Search, sort, and filter; create and edit on the dev server       |
| Boards          | `RfdBoard`, `TicketBoard`                                                             | Drag-and-drop reordering (SortableJS); writes on the dev server   |
| In-page editing | `TicketChecklist`, `WikiEditor`                                                       | Writes on the dev server                                          |

## Done when

Every `jp-vite` Vue component, data loader, and write endpoint has been moved to
Rust, or any remaining JavaScript pieces are documented here with the reason
they stay.

[RFD 139]: ../rfd/139-browser-uis-in-rust-with-leptos.md
