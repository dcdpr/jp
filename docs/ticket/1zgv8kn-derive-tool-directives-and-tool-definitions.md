# Derive tool directives and tool definitions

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

**Not at the same time as** phase 1 (T-1zgv8km) or #1473: each rewrites
`ThreadParts` or the request building of the eight providers.

Each operator state holds the tools offered at its position, each with its
definition as of that position, and `ChatQuery::tools` is removed.

- [ ] Make the states generic over the tool definition type, and resolve a
      definition from a tool's name and its config at a position through a
      function the caller passes, so `jp_conversation` depends on neither
      `jp_tool` nor the tool sources
- [ ] Fetch each MCP server's listing once per request, and build the
      definitions of each position from it and from the config at that position
- [ ] Keep the tools of a state in the order of `conversation.tools`, which is
      the order requests list them in today
- [ ] Derive `tools_offered`, `tools_withdrawn`, and `tools_changed`
- [ ] Omit a tool from each state where its definition cannot be resolved, and
      log a warning; test a tool whose invalid schema a later delta fixes, which
      is offered from that delta on
- [ ] Start no MCP server to resolve an earlier state: the servers that run are
      the ones that back the tools offered at the end of the stream, as today.
      Test that a tool of a server that is not running is omitted from earlier
      states, and that `current().tools` is the tool list of today
- [ ] Replace `ChatQuery::tools` with the definition of a forced tool that no
      state offers (`assistant.tool_choice` names a disabled tool that is not
      locked off), and declare it for that request only; test that a request
      never names a tool it does not declare
- [ ] Send `current().tools` from all eight providers
- [ ] Test tool directives across compaction and turn pruning
- [ ] Test that a tool that was never enabled is in no state

Done when every existing provider request test passes unchanged.
