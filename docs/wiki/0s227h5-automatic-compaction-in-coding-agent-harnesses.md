# Automatic compaction in coding-agent harnesses

- **Status**: Snapshot
- **Authors**: jp
- **Date**: 2026-12-17
- **Parent**: W-00pe50c
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: relevant-rfd=064
- **Label**: relevant-rfd=154
- **Summary**: How other coding-agent harnesses compact a conversation
  automatically, compared dimension by dimension with RFD D50's proposal.

This page collects how other coding-agent harnesses compact a conversation on
their own, and compares each with JP's proposal for automatic compaction, RFD
D50, which extends the manual compaction of RFD 064.
The goal is to improve that proposal with what harnesses in daily use actually
do.

Only Antigravity is collected so far.
Each harness entry records the version and date it was measured on, and
separates measured behavior from behavior inferred from documentation or
binaries.

## Dimensions

Each harness is described along the same dimensions, so entries stay comparable:

| Dimension     | Question                                                                         |
| ------------- | -------------------------------------------------------------------------------- |
| Trigger       | What is measured, against what limit, and is the limit configurable or optional? |
| Timing        | Between Turns only, or before any model request, including inside a Turn?        |
| Scope         | Is the whole history replaced, or a range, with recent Turns kept?               |
| Producer      | Which model writes the summary, with which prompt, system prompt, and tools?     |
| Kept verbatim | What survives compaction unchanged?                                              |
| Recovery      | Can the model reach the detail the summary dropped?                              |
| Storage       | Is the original history kept, and where?                                         |
| Visibility    | How does the user, or a client, learn that compaction happened?                  |
| Control       | Can a client disable, delay, or prevent it?                                      |

## Comparison

| Dimension     | RFD D50 (proposed)                                                                                    | Antigravity CLI 1.5.32                                                                                                         |
| ------------- | ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| Trigger       | Projected characters / 4 against `trigger_ratio` (0.75) of the context window. Off by default.        | Last model-reported prompt tokens plus the new input, against a threshold. Always on; the threshold can be moved, not removed. |
| Timing        | After a Turn, before persisting. A single Turn that overflows is a non-goal.                          | Before every model request, including between tool calls inside a Turn.                                                        |
| Scope         | A rolling range: `keep_first` and `keep_last` Turns stay, the band between is stripped or summarized. | The whole history is replaced by one summary message. No recent Turns are kept.                                                |
| Producer      | The summary configured on `auto.rule`.                                                                | The session's own model, system prompt, and declared tools, given the full history plus an instruction.                        |
| Kept verbatim | Turns outside the range.                                                                              | Every user request, listed in order. Nothing else.                                                                             |
| Recovery      | Raw events stay in `events.json`; the model has no access to them.                                    | The summary points the model at transcript files on disk, readable only with file tools.                                       |
| Storage       | A `Compaction` overlay event; the projection changes, the stream does not.                            | A checkpoint step in the native session; earlier steps stay in the file but are no longer sent.                                |
| Visibility    | A log line and an `Auto` source marker shown by `jp conversation print`.                              | No ACP notification. Only the reported context usage drops.                                                                    |
| Control       | `enabled`, `trigger_ratio`, `min_turns`, `auto.rule`.                                                 | `AGY_CLI_AUTO_COMPACT_OVERRIDE`. A client can also prevent one compaction by cancelling before the next model request.         |

## Antigravity CLI

Measured in December 2026 on `agy` 1.5.32 over ACP, against a mock Gemini API
endpoint that reports chosen token counts.
The identity-only agent and API-key sign-in of RFD 154 were used; whether a plan
login changes any of this is unmeasured.

### Trigger and threshold

Before each model request, `agy` adds the new input to the prompt tokens the
model reported on the previous request.
At or above the threshold, it compacts first.
With the threshold at 20,000, a previous request that reported 19,900 tokens did
not trigger it and one that reported 20,000 did; a previous request at 17,000
plus about 3,500 tokens of new prompt did.
A Turn that ends above the threshold is compacted at the start of the next one.

`AGY_CLI_AUTO_COMPACT_OVERRIDE` sets the threshold as a token count (`700000`),
with a `K` or `M` suffix (`800K`), or as a percentage of the model's context
window (`80%`).
Values above the window are ignored, as are `0`, `false`, `off`, and `-1`, so
compaction cannot be turned off.

| Setting on a 1,048,576-token window | Compaction fires            |
| ----------------------------------- | --------------------------- |
| Unset                               | Below 900,000 (under 86%)   |
| `100%`                              | Between 970,000 and 990,000 |
| `200%`, `2M`, `5000000`             | As unset                    |

The `100%` bracket contains 983,040, the window minus 65,536.
That suggests a reserve for the model's output, which is a guess.

### What a compaction does

The compaction request goes to the session's own model, with the same system
prompt and the same declared tools.
It carries the full history followed by one instruction that opens:

> You have been working on the task described above but have not yet completed
> it.
> Write a continuation summary that will allow you (or another instance of
> yourself) to resume work efficiently in a future context window where the full
> conversation history will NOT be available—only this summary.

The instruction also says not to call tools.
Its remainder was not captured.

`agy` stores the result as a checkpoint step in the native session.
The next model request carries a single message, wrapped in `<CONTEXT_SUMMARY>`,
whose content has three parts:

1. A header: "Resuming from a compaction … you have lost access to the full
   conversation history".
2. Every earlier user request, verbatim and in order, under "User Requests".
3. The model's summary, followed by "Conversation Logs": the paths of the
   session's `transcript.jsonl` and `transcript_full.jsonl`, with an instruction
   to read them for detail.

No earlier Turn, tool call, or tool result is sent again.
Inside a Turn, the request after the compaction continues the Turn from that one
message.

### What a client sees, and can do

- **Notice.** None over ACP.
  The `usage_update` that follows reports the compaction request's prompt
  tokens, then the far smaller summary, for example 21,005, then 2,005, then 15.
- **Order.** In 30 of 30 tool calls, the `usage_update` for the model request
  that issued a call arrived before that call reached the client's MCP server.
  A client therefore knows the reported usage before it answers each tool call.
- **Prevention.** Holding a tool call once the reported usage crossed the
  threshold, then sending `session/cancel`, ended the prompt with `cancelled`
  and no compaction request.
  The stored session ends with the cancelled call marked failed.
- **Later queries.** A fork of that session as it is compacts on its next
  prompt, because its last reported usage is still above the threshold.
  A fork at the previous Turn's end does not.

### Inferred from the binary

The strings in the 1.5.32 binary name more configuration than the environment
variable exposes.
The meanings below are guesses from the names and were not tested.

- **A server-delivered flag, `CASCADE_USE_EXPERIMENT_CHECKPOINTER`**, carries
  JSON with `enabled`, a `strategy` (`SAME_MODEL`, `SINGLE_PROMPT`, or
  `CHECKPOINT_MODEL`), a `max_token_limit` per variant (128K, 256K, 512K, or
  840K), `token_threshold` (50,000), `max_overhead_ratio` (0.15), and
  `max_output_tokens` (16,384 or 32,768).
  This looks like the source of the unset default.
- **A compaction configuration in the agent harness** has
  `checkpoint_interval_tokens`, `include_last_user_message`,
  `max_context_tokens`, `use_model_reported_token_count`, and
  `summary_prompt_override`.
- **A rolling checkpoint mode** validates `retain_fraction` and
  `checkpoint_fraction`, which suggests keeping a recent fraction of history
  verbatim.
  The runs above only ever showed full replacement.
- **A separate step compactor** has `ignored_tools`, `max_latest_result_bytes`,
  `max_inline_frames`, `media_byte_threshold`, and `trim_on_trajectory_size`,
  which suggests trimming large tool results and media in old steps before, or
  instead of, a full summary.
  No run triggered it.

### Not yet measured

- The unset threshold per model, and whether it follows the 128K to 840K flag
  values.
- Whether the rolling mode or the step compactor runs for any model or plan.
- Summary quality and size from a real model.
- Behavior under a plan login, where the flag values may differ.

## What this suggests for RFD D50

- **Trigger on reported usage.** Antigravity compares the model's own token
  report, not an estimate.
  D50's characters / 4 can be off by a factor of two or three, as RFD D50 notes.
  Recording per-response usage (T-0n0pgw6) would give D50 the same input, with
  the estimate as a fallback for providers that report nothing.
- **Reserve room for the output.** Antigravity's `100%` stops short of the
  window by what appears to be a maximum output reserve.
  A ratio of the whole window, as in D50, can still let the next response
  overflow; a ratio of the window minus the configured maximum output cannot.
- **Check before a request, not only after a Turn.** Antigravity also compacts
  between tool calls, so a Turn with large tool results cannot outgrow the
  window.
  D50 lists this as a non-goal.
  A cheap check before each request against a hard limit, failing the Turn
  rather than compacting, would close the overflow case (T-0n0pex2) without
  adding summary latency to every Turn.
- **Keep user requests verbatim.** Antigravity summarizes everything except the
  user's own requests.
  D50's summary covers whole Turns; keeping user messages unchanged inside the
  compacted band is a small change that protects the record of what was asked.
- **Keep recent Turns.** Antigravity drops every Turn and relies on the model
  reading transcript files back.
  D50's `keep_last` keeps recent work verbatim, which JP needs because the model
  has no file access to its own history.
  Giving it that access is RFD D39's subject.
- **Summarize with the conversation's own model, system prompt, and tools.** The
  summary request then shares the cached prefix, so it costs less input.
  D50 lets the rule choose the summary model; the default could match the
  conversation.
- **Trim before summarizing.** Antigravity's step compactor aligns with
  T-0n0pjkk: elide large tool results first, summarize only if that is not
  enough.
- **Say that it happened.** Antigravity's silence is what makes its compaction
  hard to work with from outside.
  D50's log line and `Auto` marker are the minimum; a line in the Turn's output
  costs little.

## Not yet collected

Claude Code, Codex CLI, Gemini CLI, OpenCode, and pi each compact on their own.
Add them using the dimensions above, with a version, a date, and measured
behavior separated from inferred behavior.
