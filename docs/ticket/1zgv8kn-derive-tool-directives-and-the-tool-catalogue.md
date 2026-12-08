# Derive tool directives and the tool catalogue

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: type=task
- **Parent**: T-1zgtyw5

RFD 105, phase 2, with its part of phase 3's tests.

**Starts**: after phase 1.

**Not at the same time as** RFD 065 phase 3: both rewrite `ThreadParts` and the
request building of the eight providers.

`ChatQuery::tools` carries the catalogue: every tool configured for the
conversation, enabled or not, with its definition.
Which tools are offered comes from `initial.tools` and the tool directives.

- [ ] Build the catalogue, including the tools of MCP servers whose tools are
      all disabled
- [ ] Derive `tools_offered` and `tools_withdrawn`
- [ ] Remove names absent from the catalogue from every state and every
      directive, and log them
- [ ] Filter the catalogue to `current().tools` in all eight providers
- [ ] Test tool directives across compaction and turn pruning

Done when every existing provider request test passes unchanged.
