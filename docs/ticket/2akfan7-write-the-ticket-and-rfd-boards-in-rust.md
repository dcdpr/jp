# Write the ticket and RFD boards in Rust

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=139
- **Label**: type=task
- **Parent**: T-2akerpx

`TicketBoard` and `RfdBoard` display tickets by status column and RFDs by
priority, with drag-and-drop reordering on the dev server via SortableJS.
`RfdBoard` also creates, renames, and removes milestones.

Rewrite both boards as browser-side Rust components alongside the index pages
(T-2akfan6).
Blocked on component mounting from T-1r71cfg and document metadata from
T-2akf9df.

## Open questions

- **Drag and drop.** [RFD 139] forbids adding JavaScript source files for
  browser UIs, while SortableJS is an external JavaScript dependency.
  Decide whether to implement drag-and-drop in Rust using pointer events
  (including touch) or bind SortableJS from Rust.

- [ ] Render read-only ticket board

- [ ] Render read-only RFD priority board

- [ ] Support drag reordering and milestone management on the dev server

- [ ] Remove the Vue boards (and SortableJS if unused)

[RFD 139]: ../rfd/139-browser-uis-in-rust-with-leptos.md
