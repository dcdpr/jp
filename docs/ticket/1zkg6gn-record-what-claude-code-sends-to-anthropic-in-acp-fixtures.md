# Record what Claude Code sends to Anthropic in ACP fixtures

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=task

ACP cassettes record the JSON-RPC traffic between JP and the adapter, not the
model request Claude Code then sends to Anthropic.
That request decides caching, and carries Claude Code's own additions: the
synthetic "No response requested." reply, and the `userEmail` reminder from
T-1njzkjd.

Record it beside the JP-to-adapter traffic.
Claude Code writes each request into its session JSONL as `api-request-blob`
records, which JP deletes unless `JP_DEBUG` is set.
`OTEL_LOG_RAW_API_BODIES=file:<dir>` is the documented alternative, but needs
telemetry, which JP turns off.

Replace the account email with a placeholder before committing, and keep the
recording within the private-path guard (`assert_no_private_paths`).

Moved here from T-1ngnv8p's checklist, which `main` extended after that ticket
closed.
