# Anthropic ACP qualification

- **Status**: Reference
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-09-24
- **Parent**: W-00pe50b
- **Label**: domain=llm
- **Label**: relevant-rfd=110
- **Summary**: How to qualify the Anthropic ACP subscription flow against a
  pinned `claude-agent-acp` release: prerequisites, usage accounting, and the
  live cache comparison.

The ACP subscription flow accepts `claude-agent-acp` 0.102.0 with Claude Code
2.1.321.
Model availability is decided by the runtime, not a JP allowlist.
The cache qualification fixture uses `claude-opus-5`; that choice does not
restrict ordinary queries.
Qualification uses the production provider entry point, not a separate CLI
wrapper.
Automated protocol fixtures need no runtime, credentials, or quota.
They do not prove live cache hits or subscription allowance savings.

## Prerequisites

A live run needs `claude-agent-acp` on `PATH` and an active Pro or Max login:

```sh
npm install --global --include=optional @agentclientprotocol/claude-agent-acp@0.102.0
claude-agent-acp --cli auth login --claudeai
claude-agent-acp --cli auth status --json
```

Node.js 22 or later, with npm's optional dependencies enabled.
The status must report a first-party Claude account on a Pro or Max plan rather
than an API-key source.
Disable paid Usage credits in Claude's Settings > Usage if no overage is
permitted.

## Usage accounting

The ACP transport emits a debug tracing event with a JSON `usage` field.
It is diagnostic data, not conversation metadata.
Each value is a snapshot identified by `native_session_id`, not an increment.
The live test captures this tracing event with a test-only subscriber.

- `requests` contains observed main-session model usage, keyed by native message
  ID.
  Repeated SDK observations update that entry.
  Uncached `input_tokens`, `cache_creation_input_tokens`,
  `cache_read_input_tokens`, and `output_tokens` remain separate.
  Missing or null counters mean unreported, not zero.
- `cache_creation`, when supplied, separates five-minute and one-hour writes.
- `runtime.usage` and `runtime.model_usage` retain SDK aggregate snapshots.
  These overlap the main requests and can include runtime helper activity.
  Do not add them to the request counters or infer that every model in the
  aggregate answered the user's request.
- `runtime.estimated_cost_usd` is the SDK's list-price estimate, not a bill or a
  subscription quota measurement.

Content is emitted and committed independently of usage reporting.
Replay and subagent messages do not enter the main-request accounting.
The transport logs its available snapshot when the connection finishes.
A cancelled or failed request may never receive final usage from the runtime.

## Controlled live comparison

`cache_reconstruction` replays `crates/jp_llm/tests/fixtures/acp/live.jsonl` by
default: no runtime is spawned and no allowance is spent, so it runs on every
commit like any other test.
A missing recording fails it rather than skipping it.

`RECORD=1` reaches the installed runtime instead, adds the cache measurements
only a live service can answer, and writes the recording back.
That run spends subscription allowance, so confirm paid Usage credits are
disabled in Claude's Settings > Usage first — nothing in the test can check
that for you.
No API-key fallback is configured.

From the repository root, with the pinned runtime on PATH:

```sh
RECORD=1 just test -p jp_llm cache_reconstruction --no-capture
cargo insta accept
```

The test checks the adapter and runtime versions and the active login itself,
before it spends anything.
Capture them separately when a report needs them:

```sh
claude-agent-acp --version
claude-agent-acp --cli --version
claude-agent-acp --cli auth status --json
```

Each run tags its system prompt with a fresh identifier, so an earlier run
cannot warm the initial prefix.
The test uses its own JP configuration, so workspace inquiry-model overrides do
not affect it.
It runs without tools and uses a synthetic invoice history with a long reference
prefix, a 128-token output limit, and a two-minute timeout per request.
It stops at the first failure.

The cases are:

| Case                          | What it checks                                                         |
| ----------------------------- | ---------------------------------------------------------------------- |
| Initial runtime-managed       | Claude Code creates a cache entry using its own retention policy.      |
| Reconstructed runtime-managed | An identical Thread in a different native session reads cached tokens. |
| `off`                         | The initial prefix produces neither cache reads nor writes.            |

Each successful request must also answer `INV-1042`.
Reports are printed before the cache assertions, so a failure retains the
counters that caused it.
TTL counters are retained when reported, but their values do not determine
whether the runtime-managed case passes.
Retain the reports and runtime versions; do not commit account-identifying auth
output.

The repeated runtime-managed case exercises process restart and native-history
reconstruction through JP.
It proves useful reuse, **not equivalent efficiency to continuing an existing
Claude Code session**.
To measure that separately, capture the native state immediately before the
comparison prompt, run that prompt through normal native continuation, then run
the corresponding JP Thread through reconstruction.
Hold the model, working directory, tool definitions, instructions, and content
constant; account for runtime-added context and run within the cache TTL.
JP does not enforce `short`, `long`, or custom retention durations in this flow.
Only `off` changes the runtime's caching policy.

The existing protocol and transcript fixtures cover replay exclusion, tool ID
stability, repeated SDK message IDs, runtime helper totals, configuration
mapping, and unchanged model-visible history across native bookkeeping changes.
The live test does not qualify arbitrary tool inventories or tool-result sizes.

## Context switches

JP launches Claude Code with environment variables that keep Claude Code's own
additions out of the model request (`CONTEXT_SWITCHES` in
`crates/jp_llm/src/provider/anthropic/acp/options.rs`).
`CLAUDE_CODE_SILENT_TURN_REMINDER=0` is undocumented, so a newer runtime can
stop honoring it silently.
Verify it manually when updating the pinned runtime, using the steps below.

Claude Code sends the session environment, model, and date as a `# Environment`
system message after the first prompt, and JP writes the source records for that
message into the transcript (`acp/context.rs`).
When updating the pinned runtime, run
`a_follow_up_turn_reads_the_previous_turn_from_cache` with `RECORD=1`.
Its first turn makes one request, and the test fails if the second turn does not
read that request back from the cache.
The API counts a request ending with a system message as one token longer than
the same prefix followed by an assistant text block, so the test allows one
unread token.

The test measures the cache read, not where Claude Code puts `# Environment`.
Check that the first turn's request still ends with that system message, with
the cache breakpoint on it:

1. Record with `JP_DEBUG=1` as well, which keeps the session files JP writes:

   ```sh
   RECORD=1 JP_DEBUG=1 just test -p jp_llm a_follow_up_turn_reads_the_previous_turn_from_cache --no-capture
   ```

   The test prints the first turn's usage as `{"turn":1,...}`.
   Its `native_session_id` names the session file, at
   `projects/*/<native_session_id>.jsonl` in the login's config directory.

2. Read the request back from that file:

   ```sh
   jq -s '
     (map(select(.type == "api-request-blob")) | map({(.hash): .message.role}) | add) as $role
     | map(select(.type == "api-request"))[0]
     | ((.tail | length) - 1) as $end
     | {last: $role[.tail[-1]], marked: any(.cacheControl[]; .path[0:2] == ["messages", $end])}
   ' <session file>
   ```

   The output must be `{"last": "system", "marked": true}`.
   Any other output means the runtime builds the request differently, and the
   recording no longer covers a request that ends with a system message.

The silent-turn reminder fires only after consecutive tool calls with no visible
text.
Because the live tests above run without tools, they do not cover it.
The check requires a control run, because the step threshold is controlled by a
server flag (`tengu_hushed_lark`, five steps by default) and the reminder may
not fire at all.
JP cannot be the control: it always sets `CLAUDE_CODE_SILENT_TURN_REMINDER=0`,
and setting the variable in the shell does not override it.

1. From the repository root, run the pinned runtime directly on a task that
   makes seven consecutive file reads without intermediate text:

   ```sh
   claude-agent-acp --cli -p "Read Cargo.toml, justfile, README.md, deny.toml, bacon.toml, .clippy.toml and .rustfmt.toml, one tool call per step and no text between the calls. Then reply with each file's line count."
   ```

   The newest session transcript under `projects/` in the login's config
   directory must contain at least one `silent_turn_reminder` record.
   If it contains none, the check is inconclusive; stop here.

2. Run the same task through JP with `--auth` set explicitly so an auth fallback
   cannot write the transcript under another login:

   ```sh
   JP_DEBUG=1 jp query --auth <login> -n -E -t fs_read_file "<the same task>"
   ```

   Read the transcript path from the trace log's `Keeping the derived Claude
   transcript` line rather than picking the newest file on disk.
   That transcript must contain no `silent_turn_reminder` records.

Setting `CLAUDE_CODE_SILENT_TURN_REMINDER_TURNS` in the shell does not reliably
lower the threshold during a JP run, so do not use it to force the reminder.

## Subscription observations

Record plan usage immediately before and after a controlled run, with other
account activity paused and no quota reset crossing the run.
Record the active model and cache policy alongside those observations.
The plan's usage display can be delayed or coarse; report that uncertainty
rather than derive a precise multiplier from a small change.

More cache hits for the same work generally conserve input-processing expense,
but cache hits still occupy the context window.
API pricing ratios and SDK dollar estimates are not a published formula for
subscription-window percentages.
Neither latency benchmarks nor credential-switch experiments are required by
this procedure.
