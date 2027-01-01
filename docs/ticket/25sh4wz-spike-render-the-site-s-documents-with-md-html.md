# Spike: render the site's documents with md-html

- **Status**: Done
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

- [x] Build `md-html` for Node with `wasm-bindgen --target nodejs`, and record
      its size
- [x] Route one RFD through it from a `markdown.config` hook, filling
      `env.headers` from `doc::heading`
- [x] Diff the HTML against markdown-it's for every document, and list each
      difference by the rule that causes it
- [x] Time a full `vitepress build` both ways
- [x] Write down which rules move to Rust, which stay, and whether the documents
      need any of VitePress's extras

The outcome is a comment here and an answer to T-1r71cfg's first question.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-29T07:27:27Z

## Results

Implemented on branch `ticket-25sh4wz` (not for merging).
The answer to T-1r71cfg's first question is posted there.

### Measurements

- **`md-html` runs unchanged in Node via WebAssembly.** A new crate,
  `md-html-node`, exports `render(source)` using `md_html::render_with_anchors`,
  `doc::heading` slugs, heading permalinks, title extraction, and headers.
  It compiles for `wasm32-unknown-unknown` without changes to `md-html`, `doc`,
  `comrak`, `syntect`, or `two-face`.
  `tests/render.rs` passes both natively and in Node via
  `wasm-bindgen-test-runner` with identical output bytes.
- **Module size.** `just spike-md-html-build` (`wasm-release`, no `wasm-opt`)
  produces 3,383,427 bytes uncompressed (1,494,115 bytes gzipped).
  Because static builds run without `jp`, the module must be committed alongside
  `jp vite sync` files and updated when `md-html` changes.
  `two-face` accounts for 937 KiB of grammars; the remaining size breakdown was
  not profiled.
- **Single-pass render time.** Rendering all 692 documents (`just
  spike-md-html-diff`) takes 3.5 s with markdown-it and Shiki vs. 2.5 s with
  `md-html`.
- **Cold `vitepress build` time.** 31 s with markdown-it vs. 29 s with all
  documents routed through `md-html`.
  Markdown rendering is not the build bottleneck.
- **HTML size doubles.** 6.5 MB of Markdown produces 13.2 MB of HTML with
  markdown-it vs. 27.6 MB with `md-html` (301,585 mapped spans, 0 unmapped),
  growing `dist` from 72,016 KiB to 97,600 KiB.
  The documentation site does not consume those spans.
- **Single-page routing.** With
  `JP_MD_HTML=rfd/124-source-mapped-markdown-rendering.md`, RFD 124 renders with
  `md-html` spans and one permalink per heading, while adjacent RFD 123 stays on
  Shiki.
  Outline and search behavior for the routed page still need browser
  verification.
- **Vue strips soft line breaks.** In the initial build, adjacent lines merged
  without spaces ("everyrendered", "withsource") because `md-html` emits soft
  breaks as newlines between spans and Vue's template compiler collapses
  inter-element whitespace containing newlines even inside `v-pre`.
  The hook converts newlines before inline elements outside `<pre>` into spaces
  (not yet verified in a full build).

### Corrections to initial assumptions

- **`env.headers` is unused.** In VitePress v2.0.0-alpha.21, the page outline
  reads headings with `id` attributes directly from `.VPDoc` in the browser
  (`theme-default/composables/outline.ts`), and local search splits rendered
  HTML at headings containing `<a href="#...">`
  (`plugins/localSearchPlugin.ts`).
  `pageData.headers` stays empty unless `markdown.headers` is configured.
  So the renderer needs only `id` attributes and permalinks on headings.
- **The hook point is `md.renderAsync`.** Both page transforms and local search
  call `md.renderAsync` on a shared renderer instance, so wrapping it in
  `markdown.config` routes both.
  Because routed pages bypass all markdown-it plugins, every site rule must be
  re-implemented for `md-html`.

### Differences by rule

`docs/.vitepress/spike/diff.mjs` renders all 692 documents with both renderers
and reduces output to tags and text without spans.
Every document differs because each starts with a metadata block.
All 99 differing tag kinds fall into nine categories:

| Rule               | Documents | Site                                                           | `md-html`                                 |
| ------------------ | --------- | -------------------------------------------------------------- | ----------------------------------------- |
| Metadata header    | 692       | `div.doc-meta`, status line, `<DocLabels>`, `<TicketChildren>` | Bullet list (4,510 fields total)          |
| Code block wrapper | 294       | `div.language-x`, copy button, language label (1,789 blocks)   | `pre > code.language-x`                   |
| Mention links      | unknown   | One link per mention                                           | Plain text                                |
| Task lists         | 179       | `li.task-list-item`, classed checkbox, `<label>` (787 items)   | `<li><input type="checkbox">`             |
| Alerts             | 67        | `div.tip.custom-block.github-alert`, title `TIP` (111 alerts)  | `div.markdown-alert-tip`, title `Tip`     |
| HTML comments      | 32        | Omitted                                                        | `<pre>` containing the comment (41 total) |
| Wrapped table rows | 3         | Rows merged and cells dropped                                  | Rows as written (6 more rows)             |
| Embedded component | 1         | `<WikiChildren />` mounted (W-00fjx0a)                         | Plain text                                |
| Custom heading ID  | 1         | `{#stale-file-cleanup}` sets the ID (RFD 020, twice)           | Literal text in heading and slug          |

Mention links cannot be counted directly from the diff.
The site emits 1,058 more plain links than `md-html`, while `md-html` autolinks
author email addresses in metadata blocks across 252 documents.
In RFD 020, three links to `#stale-file-cleanup` break under `md-html` because
the heading slug becomes `phase-6-stale-file-cleanup-stale-file-cleanup`.

Because reduction keeps only `class`, `href`, `id`, and `type`, two additional
attributes seen on jp.computer do not appear in the diff: `tabindex="0"` on
tables and `tabindex="-1"` on headings.

Inspecting the top 100 of 3,131 differing words showed all differences came from
metadata headers (field names, values, and omitted summaries), code-block
language labels, mention links splitting text runs, or alert title casing.

Because spans are stripped, highlighting is not captured in the HTML diff.
Of 1,537 fenced code blocks with a language tag, `md-html` highlights 1,428, 75
are `text`, and 34 use unrecognized tokens: `jsonc` (10), `console` (9), `wit`
(8), `abnf` (2), `shell` (2), `jsonl` (1), `powershell` (1), and `scheme` (1).
Shiki highlights the sampled `wit`, `console`, and `powershell` blocks.

### VitePress extensions used

Documents use only two VitePress extensions: custom heading IDs (RFD 020) and
code-block wrappers.
No document uses `:::` containers, `[[toc]]`, `// [!code]` annotations, fence
line highlights or titles, code groups, snippets/includes, footnotes, emoji
shortcodes, frontmatter, images, or embeds.

### Rule migration summary

- **Removed:** `join-inline-code.mjs` and `escape-html.mjs` (both workarounds
  for `@mdit-vue/plugin-component`, which `md-html` does not run).
  `join-inline-code.mjs` also caused the wrapped-table bug above.
  `escapeInlineCodeInterpolation` is replaced by static HTML isolation.
- **Move to Rust:** metadata headers, mention links, task lists with
  `data-checklist-item`, embeds, code-block wrappers, alert and table theme
  markup, and omitting HTML comments.
  Core logic for most of these already exists in Rust (`doc::metadata`,
  `doc::references`, `ticket::checklist`, and `jp-wiki`'s `embed.rs`).
- **Can stay in JavaScript:** repository links and `.md` link rewriting as a
  pass over `href` attributes (prototyped via `repositoryLinkFor`, though
  `env.links` is not populated yet).
- **Open issue:** mounted components (`<DocLabels>`, `<TicketChildren>`,
  `<WikiChildren>`, and inline document components) cannot sit inside `v-pre`
  and require splitting rendered pages around component boundaries.

### Bugs found during the spike

- Static builds emit duplicate heading permalinks, duplicate task-list
  checkboxes, and double-wrapped code blocks, with `data-checklist-item`
  missing.
  Filed as T-2agpz8c (not visible in single-renderer scripts).
- `join-inline-code.mjs` merges wrapped table rows in RFD 027, RFD 055, and RFD
  075 when a backtick pairs across lines, causing markdown-it to drop overflow
  cells (RFD 075's Landlock table loses `create`, `update`, `delete`, and
  `NetRule`).
  Filed as T-2agz6cg.
