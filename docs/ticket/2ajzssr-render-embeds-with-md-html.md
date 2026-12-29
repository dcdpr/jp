# Render embeds with md-html

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=md-html
- **Label**: relevant-rfd=127
- **Label**: type=task
- **Parent**: T-1r71cfg

Embeds are the last site rule not yet implemented in `md-html-node` (T-2ahq9z4).
An embed ([RFD 127]) is a standalone image paragraph referencing a section of
another document or line range of a workspace file, rendered inline:

```md
![Pinned Conversation](0a1b2c3-glossary.md#pinned-conversation)

![Links::by_rfd](../../crates/plugins/command/rfd/src/links.rs#L88-L125)
```

No document in this repository currently uses embeds, so removing the old
markdown-it renderer is blocked until `md-html-node` supports them.

## Current behavior

`site/jp-vite/embed.mjs` processes markdown-it tokens as follows:

- Embedded sections are parsed in the context of their source document so
  reference links and relative links resolve against that document.
- Embedded headings shift to sit beneath the enclosing heading level and omit
  anchor IDs.
- Workspace file line ranges render as syntax-highlighted code blocks in the
  file's language.
- Each embed renders in a `.jp-embed` container whose header links to the
  source.
- Nested embeds are supported, and circular embeds fail the build.
- Any image link pointing to a Markdown document or non-image workspace file
  must be a valid embed or the build fails.
- Embedded file paths are added to `env.includes` so VitePress rebuilds the page
  when an embedded file changes.

`jp wiki show` expands embeds using `jp-wiki`'s `embed.rs`, and `jp wiki check`
enforces the same validation rules.

## Open design questions

- **File loading.** The WebAssembly module cannot read the filesystem directly.
  The Node host must supply the contents of embedded files (including nested
  embeds), either via a two-pass request/resolve loop or by pre-scanning in the
  host.

- **Shared implementation.** `jp-wiki`'s `embed.rs` expands embeds into Markdown
  for CLI output.
  Evaluate whether `md-html-node` can share its embed discovery and target
  resolution logic rather than writing a third implementation.

- **Byte ranges.** Embedded text comes from another file, so source byte ranges
  would index into that target file.
  The documentation site omits ranges, while the review UI would need ranges to
  identify their source file.

- [ ] Decide how the Wasm module receives embedded file contents

- [ ] Render embedded document sections inline

- [ ] Render embedded workspace file line ranges as code blocks

- [ ] Support nested embeds and report circular embeds

- [ ] Record embedded files in `env.includes`

[RFD 127]: ../rfd/127-in-repo-project-wiki.md
