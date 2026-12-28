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
supports.
If a tool does not support the platform where its command runs, omit the tool
from the turn with a notice, matching the behavior for tools from a refused
plugin.

Open points:

- The setting name and format, and how platforms are specified (an operating
  system or a full target).
- Whether MCP servers under `providers.mcp` need the same setting.
- Which platform applies when tools run on the same host as `jp`.
