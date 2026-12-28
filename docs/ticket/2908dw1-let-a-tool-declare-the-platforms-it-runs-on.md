# Let a tool declare the platforms it runs on

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-26
- **Label**: domain=tooling
- **Label**: package=jp_config
- **Label**: type=enhancement

A tool definition cannot declare which platforms its command supports.
The `debug_app_*` and `ios_*` tools in this repository only work on macOS.

When a turn executes tools on another platform, such as through a runner in a
Linux VM, unsupported tools are still offered to the assistant and fail when
called.
The user has to disable them manually for that runner.

Add an optional setting on a tool definition to declare the platforms it
supports:

- Availability is checked against the platform of the execution environment
  where the tool runs, including built-in local execution (where the host
  platform applies).
- If an enabled tool does not support that platform, omit it from the turn with
  a notice, recording the omitted tool name and platform-mismatch reason
  directly (covering `local` and `builtin` tools that have no plugin or MCP
  server).
  If T-1sndsgg has already landed, extend `QueryCompleteResponse.unavailable`
  in this ticket to report platform-omitted tools on delegated turns; if this
  ticket lands first, emit the turn notice here and update T-1sndsgg to include
  platform-omitted tools alongside refused plugins and skipped MCP servers.
- If the user forces an unsupported tool for the turn (`--tool-use <name>` or
  `assistant.tool_choice`), fail before the turn starts rather than omitting the
  tool, matching `refuse_forced_tool`.

Open points:

- The setting name and format, and how platforms are specified (an operating
  system or a full target).
- Whether MCP servers under `providers.mcp` need the same setting.
