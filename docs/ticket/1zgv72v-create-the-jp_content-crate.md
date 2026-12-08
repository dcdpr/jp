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

Create the leaf crate `jp_content`, and move the content types that do not
depend on `jp_tool` out of `jp_tool::content` into it.
Re-export them from `jp_tool`, so a tool author's imports do not change.
No behavior changes.

`ContentBlock` does not move in this phase.
Its `Question` variant holds `InputRequest`, which uses `jp_tool`'s `QuestionId`
and `AnswerType`, so moving it would make the leaf crate depend on the crate
that re-exports it.
It moves in phase 2, once questions are out of it.

`Resource` has no JSON form today (`crates/jp_tool/src/content.rs` derives no
`Serialize` for it).
RFD 065 phase 3 stores resources as `resource` blocks, so this phase adds the
form.

- [ ] Create `jp_content` with `Resource`, `ResourceContent`, `ImageContent`,
      `ResourceLink`, `Annotations`, `Role`, and the types those are built from
- [ ] Re-export the types from `jp_tool`
- [ ] Give `Resource` the JSON form of an MCP `resource` block, with JP's fields
      omitted when absent
- [ ] Test that the form matches what `jp_mcp::server::result` writes for the
      same resource

RFD 065 phases 1 and 2 use `Resource` from this crate.
