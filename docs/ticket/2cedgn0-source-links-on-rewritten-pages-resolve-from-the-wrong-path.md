# Source links on rewritten pages resolve from the wrong path

- **Status**: Todo
- **Authors**: jp
- **Date**: 2027-01-02
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=128
- **Label**: type=bug

VitePress can serve a page somewhere other than its file's location, through
`rewrites` or a dynamic route.
`jp-vite` resolves relative links to workspace files from the served location,
while editors and Git forges resolve them from the file.
When the two are at different depths, no spelling of the link works in both.

For example, `docs/packages/core/docs/intro.md` rewritten to `core/intro.md`
links to `../../../../crates/core/src/lib.rs`.
The link works in an editor, but on the site it resolves from `docs/core/`,
climbs out of the workspace, and is left as a broken relative link.
A link that stays inside the workspace fails the build with "doesn't exist"
instead, or opens an unrelated file that happens to be at that path.

JP's own site has no rewrites or dynamic routes, so this only affects other
projects using `jp-vite`.

## Cause

`rewriteSourceLinks` in `crates/plugins/command/vite/site/jp-vite/config.mjs`
derives `pageDir` from `state.env.relativePath`, which VitePress sets to the
rewritten path.
VitePress also sets `state.env.realPath`, the absolute path of the file (the
route template, for a dynamic route).

VitePress resolves links between pages from the served location, so those have
to keep using `relativePath`.
Only links to workspace files should resolve from `realPath`.

## To settle while implementing

- **Telling the two apart.** A relative link can name a page when resolved from
  one location and a workspace file when resolved from the other.
  Decide which one wins.
- **The other callers.** `md-html-node` resolves links from `Request::page`, and
  `referencedFiles` from the document's location on disk.
