# The site renders heading permalinks and checkboxes twice

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: type=bug

In a static build of the documentation site, every heading on an RFD, ticket, or
wiki page renders two permalinks, and every task-list item renders two
checkboxes (with the second nested inside the `<label>` of the first).
No checkbox includes `data-checklist-item`, which `theme/TicketChecklist.vue`
uses to make ticket checklists editable.

Found during T-25sh4wz.

## Observed behavior

Both on jp.computer and in a local `just build-docs` build (VitePress
2.0.0-alpha.21), the T-25sh4wz page shows:

- 4 `h2` headings and 8 `a.header-anchor` links.
  The second permalink on each heading has `aria-label="Permalink to “The spike
  &#8203;”"` because it includes the zero-width space from the first link.
- 5 `li.task-list-item` entries and 10 `input[type=checkbox]` elements, nested
  as `<input id="task-item-5"><label><input id="task-item-0"><label>...`.
- The list carries class `task-list-container` instead of `contains-task-list`
  from `tasklist.mjs`, and 0 checkboxes have `data-checklist-item`.

W-0rhnyj1 on jp.computer has 7 `h2` headings and 14 permalinks.

Code blocks are also double-wrapped.
In the local build, W-00dxyb9 has 29 `pre` elements, 58 `div.language-*`
wrappers (29 nested inside another), 58 copy buttons, and 58 language labels.

Calling `createMarkdownRenderer` once does not reproduce the duplication.
`docs/.vitepress/spike/diff.mjs` on branch `ticket-25sh4wz` renders all 692
documents with a single renderer and produces 787 checkboxes for 787 task-list
items, 1,789 copy buttons for 1,789 code blocks, and one permalink per heading.
Lists still receive `task-list-container` in that run, showing that the built-in
task-list plugin shadows `tasklist.mjs` even without double registration.

Not yet checked: the dev server (`jp vite serve`), including whether toggling a
checklist item on a ticket page still works there.

## Likely cause

Two issues in `src/node/markdown/markdown.ts`.
The first is confirmed by the single-renderer run above; the second is inferred
from reading VitePress source code.

- **Built-in task-list plugin shadows `tasklist.mjs`.** VitePress enables
  `@mdit/plugin-tasklist` by default.
  It converts `[ ]` into a checkbox before `jp_vite_task_lists` runs, so
  `renderTaskLists` sees no checkbox markers and adds neither its classes nor
  `data-checklist-item`.
  `js-tests/tasklist.test.mjs` still passes because it invokes `renderTaskLists`
  directly on tokens that bypassed the built-in plugin.
- **Built-in plugins register twice on one renderer.** `createMarkdownRenderer`
  caches the renderer in a module variable and is called concurrently from two
  `configResolved` hooks (page rendering and local search).
  Both calls pass `if (md) return md`, await the highlighter, assign `md = new
  MarkdownItAsync(...)`, and await `options.preConfig(md)`.
  When the first call resumes, `md` points to the second renderer instance, so
  both calls register every built-in plugin on it.
  That registers two anchor rules, two task-list rules, and two code-block
  wrappers.
  The second permalink label matches this execution order because
  `jp_vite_escape_html` runs between the two anchor rules and turns the first
  permalink's `html_inline` token into plain text, which the second anchor rule
  reads as part of the heading title.

`oncePerRenderer` in `site/jp-vite/config.mjs` guards JP's own hooks against
double registration, but nothing guards VitePress's built-in plugins.

## Next steps

- Set `markdown.tasklist: false` in `withJpVite` so `tasklist.mjs` is the only
  task-list plugin.

- Move `join_multiline_inline_code` from `preConfig` into `config`.
  `withJpVite` only sets `preConfig` to register that rule after `normalize`,
  and awaiting `preConfig` is what allows the two `createMarkdownRenderer` calls
  to interleave.
  Verify in a full build whether removing `preConfig` eliminates the race.

- Report the double-registration bug upstream to VitePress.

- [ ] Confirm the cause in both a static build and `jp vite serve`

- [ ] Emit one permalink per heading and one checkbox per item, covered by a
      test using the VitePress renderer

- [ ] Restore `data-checklist-item` on ticket description checklist items
