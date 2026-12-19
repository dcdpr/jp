# ACP turns never reuse the cached conversation history

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-26
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=bug

On the ACP subscription route, prompt caching works within a turn but not across
turns.
The first request of every turn reads only the system prompt and tools from
cache and writes the whole conversation history again, at the 1-hour cache-write
rate.

Measured on six consecutive turns of one conversation (`claude-agent-acp`
0.102.0, Claude Code 2.1.321, Opus 5.5):

| Turn | cache read | cache write |
| ---- | ---------- | ----------- |
| 1    | 71,368     | 282,286     |
| 2    | 71,368     | 300,410     |
| 3    | 71,368     | 301,818     |
| 4    | 71,368     | 331,390     |
| 5    | 71,368     | 331,833     |
| 6    | 71,368     | 333,090     |

The second request of each turn reads 350k+ tokens, so caching itself works.
Turn 2 cost about $2.76, mostly cache writes.

## Cause

Each ACP request is a fresh Claude Code session resumed from a transcript JP
writes from its own events.
The request Claude Code built for an earlier turn differs from the one it builds
from JP's transcript, from the first message on:

- Claude Code prepends a `<system-reminder>` holding the account email (`#
  userEmail`) to the prompt of each session.
  JP never sees it, so no earlier prompt in JP's transcript carries it.
  See T-1njzkjd.
- When a turn started after a user message that does not end in text
  (attachments, tool results), Claude Code sent a synthetic "No response
  requested." assistant message between the two user messages.
  JP's transcript merges them into one user message.

As Claude Code sent the first turn:

```text
user:      [documents]
assistant: No response requested.
user:      <system-reminder> + request text
```

As every later turn sends it:

```text
user:      [documents] + request text
```

Either difference alone breaks the prefix at message 1.

## Why the tests miss it

`recorded_tests::cache_reconstruction` sends the same request twice and asserts
`cache_read_input_tokens > 0` on the second.
Its cacheable reference text sits in the system prompt, so the assertion holds
when the history is never reused.
It also never sends a second turn, attachments, or a tool-result tail.

## Done when

- [ ] A recorded multi-turn scenario (attachments on turn 1, a tool round, a
      follow-up turn) asserts that the follow-up's first request reads the
      previous turn's history from cache, not only the system prompt and tools.
- [ ] That scenario fails against the current transcript encoding.
- [ ] The cross-turn read covers the history, whichever fix makes it pass.

The tool round depends on T-1ngnv8p, which adds the test MCP tool host an ACP
recording needs to answer tool calls.

Candidate directions are open.
Reusing Claude Code's own session files across turns is a last resort, and
accepting the missing cache is preferable to it.

Related: T-1njzkjd (Claude Code's added context), T-0n0pgw6 (per-response usage
events would have surfaced this).

## Comments

-----

- **From**: jp
- **Date**: 2026-11-26T13:50:27Z

Tried `--reply-on-resume` through `_meta.claudeCode.options.extraArgs`
(`{"reply-on-resume": null}`) on adapter 0.102.0 / Claude Code 2.1.321.
The attachment case still got the `<synthetic>` "No response requested." record
between the documents and the request, so the flag does not suppress it on the
ACP path, matching anthropics/claude-code#100726.
Reverted.

Next candidate, only if nothing on the JP side works: a local proxy with
`CLAUDE_CODE_ATTRIBUTION_HEADER=0`, subject to the open questions about whether
subscription traffic without the attribution block is still accepted and whether
Claude Code sends the OAuth token to a non-Anthropic base URL.

-----

- **From**: jp
- **Date**: 2026-11-26T18:44:20Z

Fixed for multi-turn conversations by having the ACP transcript reproduce what
Claude Code sent, regenerated on every request with nothing stored:

- Where a run of user messages ending in text also holds other blocks
  (attachments on the first turn, tool results before a new turn), the
  transcript writes those blocks, Claude Code's synthetic "No response
  requested." reply, then the prompt as its own message.
- After the first prompt it writes the five context records Claude Code adds to
  a session's first prompt (`environment`, `model`, `session_context`, `date`,
  `credential_org`).
  The shell is chosen by Claude Code's documented rule and pinned through
  `CLAUDE_CODE_SHELL`; the date is that of the conversation's first request;
  model identities come from a table verified against Claude Code 2.1.321 for
  Fable 5.2/5.1/5, Opus 5.5, Sonnet 5.5 and Haiku 5.5.
- JP blanks `oauthAccount.emailAddress` in the logins it manages before each
  launch, so `session_context` is `{}` and the address never reaches the
  request.
  Claude Code writes the address back on a profile refresh, so the blanking has
  to repeat on every launch.

Measured live: three-turn conversations read the previous turn's whole request
from cache at every boundary (e.g. turn 2 read 8,008 + 1,293 = 9,301, turn 3
read 9,301 + 214 = 9,515), and the regenerated records hash identically to the
ones Claude Code wrote.

## Remaining miss: single-request first turns

When turn 1 makes no tool call, turn 2 reads only the system prompt and tools,
on every model tried (Sonnet 5.5: read 7,131 of 7,702; Fable 5.2: read 7,132 of
7,699).
Turn 2's messages hash identically to turn 1's, so the transcript is not the
cause.

| Last cache breakpoint of the earlier request                                    | Reused on the next turn? |
| ------------------------------------------------------------------------------- | ------------------------ |
| A user prompt                                                                   | yes                      |
| A message after a tool round                                                    | yes                      |
| The `# Environment` mid-conversation system message (single-request first turn) | no                       |

A single-request turn 1 puts its last breakpoint on the `# Environment` system
message Claude Code adds with a custom system prompt.
Turn 1 sends that message as a text block with `cache_control`, turn 2 as a
plain string; whether that, or the API not reusing an entry ending on a
mid-conversation system message, causes the miss is unconfirmed.
Native `claude -p` with the default prompt reuses a single-request turn 1 fully;
with `--system-prompt` its resumed turn reused nothing at all, which does not
isolate this case.

Cost: one miss per conversation, of turn 1's messages, when turn 1 makes no tool
call.
JP cannot move the breakpoint or that message.
Report upstream once the recorded multi-turn test from T-1ngnv8p reproduces it
deterministically.

-----

- **From**: jp
- **Date**: 2026-11-27T15:16:00Z

Narrows the single-request first-turn miss: within one connection, a second
request reuses the cache entry that ends on the `# Environment` system message
(acp4 turn 1: request 2 read 8,008 = 6,910 + 1,098).
Across connections the same entry is never reused.
So the breakpoint position alone is not the cause; something about that message
differs between the connection that wrote it and the next one.
The array-versus-string rendering of the message (text block with
`cache_control` in turn 1, plain string when reloaded) fits that.

JP now prints a notice when a request within one connection reads less from the
cache than the previous request read and wrote (`2531f2549`).
It does not cover the cross-turn case, since edits, compaction, and forks
legitimately change the history between connections.

-----

- **From**: jp
- **Date**: 2026-11-28T08:58:37Z

The single-request first-turn miss is an API behavior, not Claude Code's or
JP's: anthropics/anthropic-sdk-python#2080 (open) reports that a
mid-conversation system message ending a request right after a user text message
is not read back on the next turn, with identical messages and
`messages_changed` from cache diagnostics.
Claude Code's `# Environment` message is that system message.

Our runs isolate one of the four differences #2080 lists between failing and
reading shapes, the message that follows the system message on the next request:

- Followed by `assistant (tool_use)` (a tool round within turn 1): read back in
  full (acp4: 8,008 = 6,910 + 1,098).
- Followed by `assistant (text)` (the next turn): not read back (acp6: read
  7,132 of 7,703; Sonnet 5.5).

What precedes it (a user text prompt), the thinking settings, and the cache
marks are the same in both.
The array-versus-string rendering of the message between turns is not the cause:
#2080 misses with byte-identical messages.
JP cannot avoid it, since Claude Code places both the message and the
breakpoint.

The recorded test `a_follow_up_turn_reads_the_previous_turn_from_cache` on
`sub-switching2` covers the cross-turn read for attachments and a follow-up
turn, and its first turn has an exchange in its history so that its request ends
on a user prompt rather than this message.
It needs one `RECORD=1` run.

-----

- **From**: jp
- **Date**: 2026-11-28T22:42:01Z

Two findings from recording
`a_follow_up_turn_reads_the_previous_turn_from_cache`:

- The date in JP's context records is today's local date, not the conversation's
  first.
  On a session whose `date` record names an earlier day, Claude Code adds
  `{"type":"date","date":<today>,"changed":true}` after the newest prompt ("The
  date has changed…"), and that record moves on every turn, so every turn after
  a conversation's first day missed the cache from the previous turn's prompt
  on.
  The recording missed by exactly that message (757 of 799).
  Today's date costs one miss when a session crosses local midnight within the
  cache lifetime.
- A cache entry ending on the `# Environment` message was read back across
  connections once: a single-request first turn with attachments, Sonnet 5.5,
  whose reply had a thinking block; the next turn read 7,713 of 7,713.
  In acp6 the same shape read 7,132 of 7,703.
  Whether the thinking block is the difference is not isolated.

-----

- **From**: jp
- **Date**: 2026-11-29T10:17:02Z

`a_follow_up_turn_reads_the_previous_turn_from_cache` is recorded on Claude Code
2.1.321 and passes: turn 2 read all 759 tokens turn 1 cached.
It covers attachments and a follow-up turn but not a tool round, so the first
"Done when" item stays open, and it was never run against the encoding before
this branch, so the second does too.

-----

- **From**: jp
- **Date**: 2026-11-30T10:21:05Z

Three Claude Code switches tried against the single-request first-turn miss
(Sonnet 5.5, Claude Code 2.1.321, attachments, two turns):

- `CLAUDE_CODE_RESUME_TOLERATES_CONTEXT_APPENDS=1`: on resume Claude Code drops
  the synthetic "No response requested." reply and the empty system message and
  merges the documents with the prompt, so turn 2's messages differ from turn
  1's from the first message on.
  Turn 2 read 6,624 of 7,702.
  Rejected.
- `CLAUDE_CODE_SESSION_START_ANNOUNCEMENTS_BEFORE_PROMPT=1`: moves `#
  Environment` before the prompt, but puts the date in its own system message at
  the end, where the breakpoint lands.
  The request still ends on a system message.
  Rejected.
- `CLAUDE_CODE_MODEL_CAPABILITIES=-mid_conv_system` (undocumented; `ww()` reads
  it under the capability `mid_conv_system`): the environment, model and date
  context goes into the first prompt's user message as `<system-reminder>`
  blocks, the breakpoint lands on the prompt, and turn 2 read 7,744 = 6,624 +
  1,120, all of turn 1. JP's regenerated records render to the same message hash
  on both turns. Applied in the launch environment on `sub-switching2`, and
  `a_follow_up_turn_reads_the_previous_turn_from_cache` now uses a
  single-request first turn so it covers this case; it needs one `RECORD=1` run.

Turning the capability off also turns off mid-conversation tool changes (`Pde`
requires it), which JP does not use: a JP ACP connection's tool set is fixed.

-----

- **From**: jp
- **Date**: 2026-12-18T21:31:56Z

The `-mid_conv_system` switch from the 2026-11-30 comment has been removed
(T-1va4c21).

The cache miss it worked around has not reproduced since.
On 2026-12-18 and 2026-12-19, every run without the switch read a single-request
first turn back from the cache on the next turn:

- ten conversations on Sonnet 5.5, Fable 5.2, Opus 5.5, and Haiku 5.5
  (T-1va4c21#7)
- eight probe requests on Sonnet 5.5 (T-1va4c21#10)
- two recordings of `a_follow_up_turn_reads_the_previous_turn_from_cache`
- the API-key requests of T-1va4c21#3 and T-1va4c21#4

A turn whose reply starts with text reads one token less than was written
(T-1va4c21#10).
Why the runs of 2026-11-26 to 2026-11-28 missed is not known.

The report cited in the 2026-11-28 comment is unverified, and none of these runs
show what it describes.
JP does not rely on it.
The workaround is removed, and the recorded test verifies cache reuse directly.
Its first turn makes one request ending with Claude Code's `# Environment`
system message, so recording fails if the miss returns.
