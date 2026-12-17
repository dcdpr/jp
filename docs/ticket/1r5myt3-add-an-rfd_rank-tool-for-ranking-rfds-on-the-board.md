# Add an rfd_rank tool for ranking RFDs on the board

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-24
- **Label**: domain=plugins
- **Label**: relevant-rfd=116
- **Label**: type=feature

`jp rfd rank` moves an RFD on the priority board, and refuses an order that puts
an RFD above one it requires or extends.
No tool exposes it: `.jp/mcp/tools/rfd/` has `draft`, `promote`, `rename`,
`renumber`, `extend`, `require`, `supersede`, `abandon`, `list`, and `show`.

An assistant asked to rank RFDs can only edit `docs/rfd/.priority.json` by hand,
which skips the order check.
That happened on 2026-11-24 for RFDs 149, 066, 143, 148, and 147.

`rfd_require` and `rfd_extend` have the matching gap from the other side.
They record a dependency without looking at the board, so a new link can leave
the board out of order with nothing reporting it.
On the same day, `rfd_require 065 066` succeeded while 065 sat at rank 7 and 066
at rank 32.

- [ ] Add an `rfd_rank` tool: `id`, and one of `before`, `after`, or `backlog`
- [ ] Describe it in the `rfd` skill
- [ ] Decide whether `rfd_require` and `rfd_extend` report a board order they
      break
