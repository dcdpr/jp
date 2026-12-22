# Spike: render the site's documents with md-html

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-20
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=116
- **Label**: relevant-rfd=139
- **Label**: relevant-rfd=140
- **Label**: type=task
- **Parent**: T-1r71cfg

Answers T-1r71cfg's first question, "One renderer", by trying the first of its
two directions: `md-html` renders the RFDs, tickets, and wiki pages for the site
too, so the review page and the site show a document the same way and every
rendering rule is written once, in Rust.

## What the investigation found

- **Where it plugs in.** `withJpVite` already owns VitePress's markdown-it hooks
  (`site/jp-vite/config.mjs`).
  A `markdown.config` hook can route the documents (pages under the RFD, ticket,
  and wiki routes) to another renderer and leave the site's own pages, which
  hold Vue components such as `<RfdIndex/>`, on markdown-it.
- **Raw HTML is no obstacle.** The documents already have their raw HTML escaped
  (`escapeDocumentHtml`), as `md-html` does, so their HTML holds nothing Vue
  reads as a component.
  Interpolation (`{{ }}`) still has to be escaped, as
  `escapeInlineCodeInterpolation` does now.
- **How Node calls Rust.** A static `vitepress build` runs without `jp`
  (`src/settings.rs`), so a call into a running `jp` process can't be the only
  path.
  A WebAssembly build of `md-html` for Node works in both: `comrak` is pure
  Rust, and the highlighting uses `syntect`'s `fancy-regex` engine, not
  Oniguruma.
  Its size is the open number: the `two-face` grammar and theme dumps are
  several MB.
- **What the site's rules have in Rust already.** Heading slugs (`doc::heading`,
  which `jp wiki check` uses and which mirrors `slugify.mjs`), the metadata
  block (`doc::metadata`, mirroring `metadata.mjs`), and embeds (`jp-wiki`'s
  `embed.rs`).
  Still JavaScript only: mention links (`references.mjs`), repository link
  rewriting, task-list rendering with checklist editing (`tasklist.mjs`), the
  compact metadata header (`meta-header.mjs`), and joining multi-line inline
  code (`join-inline-code.mjs`).
- **What VitePress adds that `md-html` lacks.** Shiki's extras (line highlights,
  `// [!code ...]` notation, code groups, block titles), `:::` containers, emoji
  shortcodes, `[[toc]]`, and the `env.headers` VitePress reads for the page
  outline and the local search index.

## The spike

A throwaway branch, not merged:

- [ ] Build `md-html` for Node with `wasm-bindgen --target nodejs`, and record
      its size
- [ ] Route one RFD through it from a `markdown.config` hook, filling
      `env.headers` from `doc::heading`
- [ ] Diff the HTML against markdown-it's for every document, and list each
      difference by the rule that causes it
- [ ] Time a full `vitepress build` both ways
- [ ] Write down which rules move to Rust, which stay, and whether the documents
      need any of VitePress's extras

The outcome is a comment here and an answer to T-1r71cfg's first question.
