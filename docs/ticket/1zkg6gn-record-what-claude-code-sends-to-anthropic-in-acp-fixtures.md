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

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T16:32:37Z

Session file structure observed during the T-1va4c21 runs on 2026-12-18 (Claude
Code 2.1.321).
The file JP writes is the one Claude Code appends to, so keeping it
(`JP_DEBUG=1`, or a recording that clears `NativeArtifact::path`) is enough to
read the request back.

Claude Code adds three record types:

- **`api-request`**, one per request: `params` (model, betas, `thinking`,
  `output_config`, `context_management`, `max_tokens`), `shapeHash`,
  `cacheControl` (the path of each breakpoint, such as `["messages", 7,
  "content", 0]`), and `tail`, the hash of each message in order.
  `keep` counts the leading messages carried over from the previous request in
  the session, so a subsequent request in a tool round lists only the new
  messages.
- **`api-request-shape`**, one per distinct `shapeHash`: `shape.system` and
  `shape.tools` as sent.
- **`api-request-blob`**, one per message that is not a transcript record sent
  as is: `hash` and `message`.
  That covers every `role: system` message, and each user message that Claude
  Code modified with `<system-reminder>` blocks.

A hash in `tail` without a blob is a user or assistant record of the transcript,
sent unchanged.
Matching those records to their hashes requires Claude Code's message hash
function, which these runs did not reproduce.
Because the same message produces the same hash across sessions, a known request
can identify them.

The assistant record of each response names its request in `requestRef` and
holds `message.usage` and `message.input_transformations`, which lists the
thinking blocks the API dropped.

Besides the email, a committed recording needs placeholders for the account and
organization UUIDs in the `session-owner` record and the organization UUID in
`credential_org`.

-----

- **From**: jp
- **Date**: 2026-12-21T14:02:26Z

A recording of the request Claude Code sends would also let a test check the
request layout, which is checked by hand today.

`a_follow_up_turn_reads_the_previous_turn_from_cache` measures a cache read.
It covers a request that ends with a system message only while Claude Code sends
its `# Environment` text as the last message of a single-request first turn
(T-1va4c21).
If a runtime update moves that message, the test still passes and no longer
covers the case.
W-00dxybe#context-switches holds the `jq` steps that check the layout on a
session file; they have run on hand-written records only.

With the request recorded, assert in that test that the first request ends with
a `role: system` message.
