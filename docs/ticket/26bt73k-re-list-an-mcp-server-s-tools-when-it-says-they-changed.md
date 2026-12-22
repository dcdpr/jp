# Re-list an MCP server's tools when it says they changed

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: domain=mcp
- **Label**: package=jp_mcp
- **Label**: type=enhancement

An MCP server may change the tools it offers while it runs and send
`notifications/tools/list_changed`.
JP's MCP client never hears it: `jp_mcp::client` connects with the unit handler
(`().serve(...)` in `try_create_client` and the HTTP transport), which drops
server notifications, and lists a server's tools once (`list_tools`).

Servers that gate tools this way only work in JP when told to list everything up
front.
WebdriverIO's MCP server (`@wdio/mcp`) hides its gesture and context tools until
a session of that platform starts, and needs `--all-tools` (or
`WDIO_MCP_TOOLS=all`) for clients that don't re-list.
That makes the whole tool set visible from the start, which is what gating was
meant to avoid.

What is open:

- Whether a re-listed tool reaches a turn already in progress, or only the next
  one: the tool definitions sent to the model are fixed per request.

- How a tool enabled in configuration but not yet listed by the server should be
  handled, since previously unlisted tools are treated as unknown.

- [ ] A client handler that receives `notifications/tools/list_changed` and
      re-lists the server's tools

- [ ] A test with an upstream that adds a tool after a call, and the next
      request offering it
