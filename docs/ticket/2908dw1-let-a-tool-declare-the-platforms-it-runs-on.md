# Let a tool declare the platforms it runs on

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-26
- **Label**: domain=tooling
- **Label**: package=jp_config
- **Label**: type=enhancement

A tool definition cannot say which platforms its command runs on.
The `debug_app_*` and `ios_*` tools in this repository only work on macOS.

When the tools of a turn run on another platform, as with a runner in a Linux
VM, such a tool is still offered to the assistant and fails when called.
The user has to turn it off by hand for that runner.

Add an optional setting on a tool that names the platforms it supports.
A tool whose platforms do not include the one its command would run on is left
out of the turn with a notice, the way a tool served by a refused plugin is.

Open points:

- The name and form of the setting, and how a platform is written (an operating
  system, or a full target).
- Whether MCP servers under `providers.mcp` need the same setting.
- Which platform applies when the tools run on the machine that runs `jp`.
