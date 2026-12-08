# Create the jp_content crate

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=tooling
- **Label**: package=jp_mcp
- **Label**: package=jp_tool
- **Label**: relevant-rfd=142
- **Label**: type=task
- **Parent**: T-1zgtyw3

RFD 142, phase 1.

**Starts**: once RFD 142 is Accepted.
Needs nothing else, and can run in parallel with any other item of T-1xt7t6v.

Create the leaf crate `jp_content`, move the content types out of
`jp_tool::content` into it, and re-export them from `jp_tool`, so a tool
author's imports do not change.
No behavior changes.

- [ ] Create `jp_content` with `ContentBlock`, `Resource`, and their parts
- [ ] Re-export the types from `jp_tool`
- [ ] Point `jp_mcp` at the new crate

RFD 065 phases 1 and 2 use `Resource` from this crate.
