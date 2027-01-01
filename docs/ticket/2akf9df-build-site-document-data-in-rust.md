# Build site document data in Rust

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=doc
- **Label**: package=jp-vite
- **Label**: relevant-rfd=139
- **Label**: type=task
- **Parent**: T-2akerpx

The five data loaders in `site/jp-vite/loaders/` read every RFD, ticket, and
wiki page and pass their metadata to UI components: titles, statuses, labels,
parents, board ordering, and cross-references.
They currently parse documents in JavaScript (`metadata.mjs`,
`ticket-shared.mjs`, `rfd-shared.mjs`, `wiki.mjs`, `references.mjs`),
duplicating parsers that already exist in Rust (`doc::metadata`, `ticket`,
`jp-rfd`, and `jp-wiki`).

Generate the same data from Rust so each document format has a single parser.
The VitePress loader files remain as thin entry points that invoke Rust.

Every other ticket in T-2akerpx reads this data, so this ticket goes first.

## Open questions

- **Passing files to Rust.** Static builds run without the `jp` binary, so the
  WebAssembly module cannot read the filesystem directly; the loader reads files
  and passes their contents in.
  T-2ajzssr faces the same constraint for embeds, so both should share one
  mechanism.

- **One Wasm module or two.** Decide whether document metadata generation
  belongs in `md-html-node` or in a separate module alongside it.

- [ ] Pin the JSON output of each existing loader in a contract test

- [ ] Generate the same JSON from Rust and verify parity across JP's documents

- [ ] Remove JavaScript parsers that are no longer used
