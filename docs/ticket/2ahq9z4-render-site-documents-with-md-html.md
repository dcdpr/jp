# Render site documents with md-html

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=116
- **Label**: relevant-rfd=124
- **Label**: type=task
- **Parent**: T-1r71cfg

T-25sh4wz showed that `md-html` can render RFDs, tickets, and wiki pages for the
documentation site.
This ticket completes parity with markdown-it and switches the site to `md-html`
as its sole renderer.

Work lives on branch `ticket-25sh4wz`, which started as the spike.

## Architecture

- **`md-html`** exposes `Options` (`render_with`): VitePress theme markup
  (`Markup::VitePress`), omitted byte ranges, injected links by byte range, and
  `render_fragments` for rendering inline content within a byte range.
  It stays independent of JP document conventions.
- **`md-html-node`** (working name) implements site document rendering.
  `render_page` applies all site rules: compact metadata headers (`header.rs`,
  ported from `meta-header.mjs`), document mention links (`mentions.rs`), custom
  heading anchors, and link rewriting (`links.rs`, ported from VitePress's link
  plugin and `rewriteRepositoryLinks`).
- **Pages render as a list of parts.** Most parts are static HTML; the rest are
  Vue template tags (`<DocLabels />`, `<TicketChildren />`, `<WikiChildren />`,
  and components mounted in document prose).
- **The VitePress hook** (`docs/.vitepress/spike/md-html.mjs`) injects each
  static part via `v-html` so Vue's template compiler never parses it.
  Otherwise Vue strips significant whitespace (such as a single-space span or a
  newline between elements) and evaluates literal `{{ }}` in prose.

## Parity checks

`crates/internal/md-html-node/tests/parity.rs` renders every document and
compares it against a markdown-it snapshot written by `just spike-md-html-diff`,
reducing both outputs to tags, classes, links, and text.
It runs under `cargo test` without Node.

Before enabling wrapped-row joining, 686 of 692 documents matched identically.
The remaining 6 were RFD 027, RFD 055, and RFD 075 (where markdown-it drops
table rows, T-2agz6cg) and three tickets modified after the snapshot was taken.

Two intentional differences are normalized out of the comparison:

- **Code blocks** emit `syntect` CSS classes rather than Shiki inline styles.
- **Task lists** follow `tasklist.mjs` (`contains-task-list`, no `<label>`),
  avoiding the VitePress built-in task-list bug (T-2agpz8c).

## Decisions

- **Omit byte ranges on the site.** `Options::omit_ranges` reduces document HTML
  from 27.9 MB to 15.6 MB (compared to 13.2 MB from markdown-it).
  T-2bhq5xp records the first bug this caused and when to reconsider.
- **Syntax highlighting differences are acceptable for now.** `jsonc`, `jsonl`,
  `shell`, and `scheme` map to close grammar aliases, leaving 20 code blocks in
  4 languages unhighlighted (`console`, `wit`, `abnf`, and `powershell`).
- **Distribution.** `jp vite serve` must work standalone, and static builds
  become a single documented command such as `jp vite build`.
  `jp-vite` ships the renderer, so running a bare `vitepress build` without `jp`
  is no longer required.
- **Keep the WebAssembly module.** The site build runs in Node, and WebAssembly
  allows calling Rust without a `jp` subprocess.
  The same WebAssembly path also supports browser-side Rust on static sites,
  which the source explorer ([RFD 128]) requires.
- **Join wrapped table rows (T-2ah1atn).** Any table body row after the first
  whose first cell is empty continues the row above. 46 documents use this
  pattern.

## Non-document pages

Decided on 2026-12-29: route all site pages through `md-html`, not only RFDs,
tickets, and wiki pages.
Every page then shares one renderer, avoiding duplicate JavaScript rules for
repository links, task lists, embeds, and inline code.

Auditing the 25 non-document pages (`change-log.md` is generated at build time,
so only its stub was checked) turned up five VitePress features:

- **Frontmatter**: `index.md` uses the VitePress home layout entirely in
  frontmatter, and seven index pages set `aside: false`.
- **`:::` containers**: 6 blocks across `case-studies.md`, `features.md`, and
  `installation.md`.
- **Raw HTML**: a `<style>` block and `<span class>` in `case-studies.md`, plus
  three `<br />` tags.
- **`// [!code ++]` annotation**: one block in `case-studies.md`.
- **Components**: one per index page, already handled by `md-html-node`.

No page uses images, `[[toc]]`, code groups, or footnotes.

Resolution for each:

- **Frontmatter** is omitted from HTML by `md-html` (`Options::front_matter`),
  while the hook sends only the frontmatter block to markdown-it so VitePress
  populates `env.frontmatter`.
- **Containers, raw HTML, and the code annotation** were replaced in the
  Markdown sources: containers became GFM alerts (`> [!TIP]`), `<br />` tags
  were removed, and the highlighted code addition became a `diff` block.
  The `Features:` line in `case-studies.md` now uses plain text; inline styling
  from Markdown is deferred.
- **Non-document pages** (`Kind::Page`) skip metadata headers and auto-linked
  document mentions.

`jp-vite` is reusable across repositories, and another project might eventually
rely on extra VitePress syntax.
Because no external project uses `jp-vite` yet, routing every page through
`md-html` is the right trade-off.

## Interaction with the source explorer

The source explorer branch modifies overlapping areas, so whichever branch
merges second must reconcile three points:

- Pages rendered by `md-html` bypass markdown-it plugins, including the
  explorer's new link check, which must be ported to `md-html-node`.
- `links.rs` currently rewrites all links outside the site to the forge.
  With the explorer enabled, links to source files should target explorer pages
  instead.
- Both branches modify `docs/.vitepress/config.mts` (and
  `site/jp-vite/config.mjs` once the hook moves there).

Rendering whole source files with `md-html` is tracked in T-2aj3p8g.

- [x] Code blocks, alerts, task lists, tables, headings, and comments in
      VitePress theme markup
- [x] Compact metadata header with components outside static HTML
- [x] Document mention links
- [x] Repository links, clean URLs, and external links in Rust
- [x] Custom heading anchors (`{#id}`)
- [x] Visually compare both renderings in a browser
- [x] Merge wrapped table rows into single rows
- [x] Visually verify wrapped tables, checklists, and dark mode in a browser
- [ ] Toggle a checklist item on a ticket page under `jp vite serve`
- [x] Emit `data-checklist-item` on ticket description checklists using the
      `ticket` crate
- [ ] Embeds (T-2ajzssr)
- [x] Wire VitePress dead-link checking for routed pages
- [x] Switch syntax-highlighting theme with the site dark-mode toggle
- [x] Route non-document site pages through `md-html`
- [ ] Visually check non-document pages in a browser (home page, an index page,
      and the three pages converted from containers to alerts)
- [ ] Ship the Wasm module from `jp vite serve` and `jp vite build`
- [ ] Move the hook from `docs/.vitepress/spike/` into `jp-vite` site files and
      finalize the crate name
- [ ] Make `md-html` the default renderer and remove the replaced markdown-it
      rules
- [ ] Have the docs CI job build the Wasm module and the site through `md-html`,
      so the hook runs through Vue compilation and local search on every build
- [ ] Remove comparison-only spike files once markdown-it is removed: the
      `spike-md-html-*` recipes in the `justfile`,
      `docs/.vitepress/spike/diff.mjs`, `md-html-node`'s `tests/parity.rs`, and
      the entries for `md-html-node` in `lint-ci` and `affected-crates` that let
      that test read `docs/`

## Comments

-----

- **From**: jp
- **Date**: 2027-01-01T10:55:41Z

The source explorer's side of "Interaction with the source explorer" is done on
the branch `ticket-1b7e229`:

- `md-html-node` checks links to workspace files and points them at the
  explorer, or at the forge when the explorer doesn't show the target
  (`workspace.rs`).
  A page with a broken link fails the build, and the error names every broken
  link on the page with its line.
- The module can't read files, so `render` takes a third argument: an object
  whose `entry(path)` says what is at a path.
  `workspaceOf(md)` in `site/jp-vite/config.mjs` makes it, so the hook still
  needs that once it moves into `jp-vite`.
- Both renderers write the same 37 links to source files.

Removing the markdown-it rules can take `rewriteSourceLinks`,
`keepExplorerLinks`, `setSourceLink`, and `sourceLink` with it.
`sourceTarget` stays while `referencedFiles` in `loaders/rfd-shared.mjs` uses it
for the explorer's "Referenced by" list.

[RFD 128]: ../rfd/128-workspace-source-explorer-in-jp-vite.md
