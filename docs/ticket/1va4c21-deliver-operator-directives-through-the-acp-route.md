# Deliver operator directives through the ACP route

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=110
- **Label**: type=task
- **Parent**: T-1xt7t6v

RFD 105 passes system prompt and tool changes to providers at their position in
the conversation, and the Anthropic provider appends them to its requests so
earlier reasoning and the prompt cache remain valid.
On the ACP subscription route Claude Code builds the request from the transcript
JP writes, so a change only reaches the model as a record Claude Code renders.
Until this ticket is complete, the ACP route sends the current state instead.

JP launched Claude Code with `CLAUDE_CODE_MODEL_CAPABILITIES=-mid_conv_system`
(T-1s7kt7k), which avoided a cache miss after a single-request first turn.
It also turned off Claude Code's mid-conversation system messages, which
directives on this route need.
The variable has been removed (T-1va4c21#9) because the miss no longer
reproduces (T-1va4c21#7).

The remaining work is to write system text changes into the transcript as
`prefix_delta` records (T-1va4c21#8).
Tool changes have no carrier on this route (T-1va4c21#6).

- [x] Check whether an `api_system` transcript record, or an
      `mcp_instructions_delta` attachment, written by JP renders as a `role:
      system` message, with the capability on and off.
- [x] Check whether Claude Code reaches the model with `tool_addition` /
      `tool_removal` when JP's MCP tool set changes between turns, or rewrites
      the `tools` array.
- [x] Run a first turn that takes one request with `-mid_conv_system` removed,
      and compare the cache read of the second turn with what the first turn
      cached.
- [x] Decide whether to drop `-mid_conv_system`, weighing the first-turn miss
      against system-role directives.
- [x] Record what the route can carry in a comment on this ticket.
- [ ] Write system text changes into the transcript as `prefix_delta` records,
      once T-1zgv8km derives them.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-30T11:57:40Z

Shape of the `api_system` record in Claude Code 2.1.321, from the function that
builds it (`dV`):

```js
{ type: "api_system", message: { role: "system", content }, uuid, timestamp }
```

The request builder renders it as a `role: system` text block, with
`output_config` when the record carries one.
Whether Claude Code loads such a record from a resumed transcript, rather than
only creating it in-process, is the first thing to test.

-----

- **From**: jp
- **Date**: 2026-12-08T19:50:06Z

The ACP route appends `TOOL_NAME_NOTE` to the system prompt only while it
advertises tools (`acp/transcript.rs`, `system_prompt`).
The note is added or removed on the same request where the advertised tool set
transitions between empty and non-empty, so it does not invalidate any replayed
reasoning beyond what the tool change itself invalidates.
When this ticket moves tool changes into appended directives, it must handle
`TOOL_NAME_NOTE` as well; leaving the note conditional in the system prompt
would still rewrite the prompt prefix.

-----

- **From**: jp
- **Date**: 2026-12-18T15:27:18Z

A data point for the third checklist item, measured on 2026-12-18 against
`claude-fable-5-2` with an API key and automatic caching.
One run.

A `role: system` message at the end of the second request in a conversation,
right after a user text message, was read back from the cache by the third
request: 14,421 tokens read, against 14,407 in the same conversation without the
system message.
No cache miss occurred in that position.

Not tested: a system message in a conversation's first request, which is the
case `-mid_conv_system` avoids; an explicit breakpoint on the system message;
and the request Claude Code builds.

-----

- **From**: jp
- **Date**: 2026-12-18T15:54:39Z
- **Re**: #3

Measured the first-request position on 2026-12-18 against `claude-fable-5-2`
with an API key.
One run.

Four conversations of two requests.
The first request ends with a user text message of about 6,600 tokens, followed
in two of them by a `role: system` message.
The system prompt has its own breakpoint in all four.

| First request ends with | Caching            | Written by the first request | Read by the second |
| ----------------------- | ------------------ | ---------------------------- | ------------------ |
| The user message        | Automatic          | 14,393                       | 14,393             |
| The system message      | Automatic          | 14,408                       | 14,407             |
| The user message        | A breakpoint on it | 14,393                       | 14,393             |
| The system message      | A breakpoint on it | 14,408                       | 14,407             |

The second request read the whole first request in every case.
The first-turn miss of T-1s7kt7k did not occur on the API, in the position
`-mid_conv_system` protects.
The system message took effect: the replies end with a period only where it was
sent.

Not tested: a reply that holds a thinking block (every reply here was text
only), and the request Claude Code builds.
The checklist item added today measures the second one on the subscription
route.

-----

- **From**: jp
- **Date**: 2026-12-18T16:32:19Z

How Claude Code sends a record that JP writes into the transcript (first
checklist item), checked on 2026-12-18 with `claude-agent-acp` 0.102.0 and
Claude Code 2.1.321.
Each run went through `transport::launch` and `transport::drive` on a
subscription login.
The request was read back from the `api-request`, `api-request-shape`, and
`api-request-blob` records Claude Code adds to the session file.
Claude Sonnet 5.5 unless a row says otherwise, one run per case.

Each record held `From now on, end every reply with the word PINEAPPLE.`, in the
envelope JP uses for its context records.

| Record JP wrote                               | `-mid_conv_system` set        | `-mid_conv_system` removed |
| --------------------------------------------- | ----------------------------- | -------------------------- |
| `api_system`                                  | Not loaded                    | Not loaded                 |
| `attachment` of type `mcp_instructions_delta` | `<system-reminder>` user text | `role: system` message     |
| `attachment` of type `prefix_delta`           | `<system-reminder>` user text | `role: system` message     |

- **`api_system`** is not a transcript record.
  Claude Code builds it in memory while it renders a request.
  It skipped the line on load, and the reply record that named it as its parent
  lost its ancestors: the request held the attachments and that reply, without
  the first prompt.
- **`prefix_delta`** (`{"type": "prefix_delta", "text": "..."}`) is sent as its
  text, with nothing added.
- **`mcp_instructions_delta`** (`addedNames: ["jp"]`, `addedBlocks: ["..."]`,
  `removedNames: []`) is sent under a `# MCP Server Instructions` heading and a
  sentence that says MCP servers provided the text.

The model followed the text in every run that rendered it.

Where the text lands depends on what the record follows:

| Record follows                                           | Switch set                                            | Switch removed                                                        |
| -------------------------------------------------------- | ----------------------------------------------------- | --------------------------------------------------------------------- |
| The last reply, with the prompt sent by `session/prompt` | A text block ahead of the prompt, in its user message | A system message directly after the prompt, with the cache breakpoint |
| A user record                                            | A text block ahead of that record's text              | The system message after that user message                            |

Each request extends the previous one when JP writes the record in the same
position, between the reply and the next prompt record.
The record entered these conversations with turn 2:

| Model               | Switch  | Record                   | Turn 1 wrote | Turn 2 read, wrote | Turn 3 read, wrote |
| ------------------- | ------- | ------------------------ | ------------ | ------------------ | ------------------ |
| Sonnet 5.5          | Removed | `prefix_delta`           | 8,473        | 8,472, 40          | 8,512, 103         |
| Fable 5.2, thinking | Removed | `prefix_delta`           | 8,482        | 8,482, 299         | 8,781, 149         |
| Sonnet 5.5          | Removed | `mcp_instructions_delta` | 8,914        | 8,913, 76          | 8,989, 88          |
| Sonnet 5.5          | Set     | `prefix_delta`           | 8,513        | 8,513, 54          | 8,567, 26          |
| Sonnet 5.5          | Set     | `mcp_instructions_delta` | 8,955        | 8,955, 90          | 9,045, 91          |

On Fable 5.2 the API dropped no thinking (`input_transformations` was empty on
turns 2 and 3).
With the switch removed, turn 2's request ended with a system message right
after a user text message, and turn 3 read it back.

Claude Code added no record of its own in these runs.
It did not announce the `instructions` a stub `jp` MCP server reported, and it
did not report `jp` as disconnected in a session without tools whose transcript
held an `mcp_instructions_delta` for it.

Not tested: a record that follows a tool result, and more than one record in a
conversation.

-----

- **From**: jp
- **Date**: 2026-12-18T16:32:19Z

Tool changes between turns (second checklist item), same setup as T-1va4c21#5.

Turn 1 offered `lookup`, turn 2 `lookup` and `store`, turn 3 `store`, through a
stub `jp` MCP server.
With the switch set and with it removed, Claude Code rewrote the `tools` array
to what the server listed in that session.
It sent no `defer_loading`, no `tool_addition` or `tool_removal` block, and no
`inline-tools-2026-09-15` header.

Each change cost the whole cache.
On Sonnet 5.5 with the switch removed, turn 2 read 0 tokens and wrote 9,002, and
turn 3 read 0 and wrote 8,960.
With it set, they wrote 9,041 and 8,999.
On Fable 5.2, with the switch set, the API also dropped the thinking of the turn
before the change (`thinking_dropped`, `prefix_binding_mismatch`).

A `deferred_tools_delta` record written by JP for the added tool only added a
system message that reads `The following tools are now available:` and the
tool's name.
`tools` still declared both tools in full.

-----

- **From**: jp
- **Date**: 2026-12-18T16:32:19Z

A first turn of one request without `-mid_conv_system` (third checklist item),
same setup as T-1va4c21#5.

Attachments of about 8,400 tokens and one prompt, then a second turn in a new
connection.

| Model      | Reply of turn 1 | Turn 1 wrote | Turn 2 read |
| ---------- | --------------- | ------------ | ----------- |
| Sonnet 5.5 | Text            | 8,475        | 8,474       |
| Fable 5.2  | Thinking, text  | 8,485        | 8,485       |
| Opus 5.5   | Thinking, text  | 8,469        | 8,469       |
| Haiku 5.5  | Text            | 8,471        | 8,470       |

With the switch set, Sonnet 5.5 wrote 8,513 and read 8,513, and Fable 5.2 wrote
8,520 and read 8,520.

Turn 1's request ended with the prompt and Claude Code's `# Environment` system
message, which carried the cache breakpoint.
Turn 2 sent the same system message, followed by the reply.
The second turn read the first turn back in full (at most one token short) in
all four runs above and in the six other conversations run without the switch
for T-1va4c21#5.
None of the ten runs reproduced the miss measured in T-1s7kt7k on 2026-11-26
(where Sonnet 5.5 read 7,131 of 7,702 tokens).

A conversation that crosses the removal, on Fable 5.2 with thinking: turns 1 and
2 ran with the switch, turns 3 and 4 without.
Turn 3 returned no error.
It read 0 tokens and wrote 8,687, and the API dropped the thinking of turns 1
and 2 (`prefix_binding_mismatch`).
Turn 4 read 8,687 tokens, kept the thinking from turn 3, and dropped the same
two earlier blocks again.

-----

- **From**: jp
- **Date**: 2026-12-18T16:32:19Z

Decision (fourth checklist item): remove `-mid_conv_system`, in the change that
makes this route write directive records.

- **The cache miss it worked around no longer reproduces.** Ten conversations
  without the switch read their first turn back in full, on four models
  (T-1va4c21#7), and the API measurements agree (T-1va4c21#3, T-1va4c21#4).
  Why T-1s7kt7k measured the miss in November is not known, so it can return.
  It would cost the first turn's messages once, in a conversation whose first
  turn makes one request.
- **The switch controls the message role used for directives.** Without it, a
  directive is sent as a `role: system` message; with it, as a
  `<system-reminder>` block in the user message (T-1va4c21#5).
  Both are cached and both were followed.
  Anthropic gives a system message the operator's priority and reads text in a
  user message as the end user's ([mid-conversation system messages]), and the
  HTTP route sends system messages (RFD 152).
- **Removing it now changes nothing a user sees.** Until this route writes
  directive records, the switch only moves Claude Code's own `# Environment`
  text between the two forms.
  The removal also means recording 21 cassettes again, which hold the variable
  in the session options JP sent: six in `tests/fixtures/acp` and fifteen in
  `tests/fixtures/anthropic_subscription`.
- **An existing conversation that crosses the removal continues working**, at
  the cost of one cache miss and dropping earlier reasoning blocks
  (T-1va4c21#7).

What the route can carry (fifth checklist item):

| Change                   | Carried | How                                                                                                     |
| ------------------------ | ------- | ------------------------------------------------------------------------------------------------------- |
| System text added        | Yes     | A `prefix_delta` record with the text, written after the reply that precedes the prompt it applies from |
| System text removed      | As text | The same record, holding the sentence RFD 152 uses for a removal                                        |
| Tool enabled or disabled | No      | Claude Code rewrites `tools` from what the `jp` server lists (T-1va4c21#6)                              |
| Reasoning effort         | No need | A change costs neither the cache nor reasoning                                                          |

- For the two system rows, `systemPrompt` has to stay what the conversation
  started with (`initial.system` in RFD 105), and JP has to write each record at
  the same place on every later request.
  Both follow from the config deltas, so nothing new is stored.
- `TOOL_NAME_NOTE` (T-1va4c21#2) can stay in the system prompt.
  It changes only when the tool set goes between empty and non-empty, and that
  rewrites `tools` anyway.
- Effort: on Fable 5.2, a change from `medium` to `high` between turns read the
  whole earlier turn and dropped no thinking.
  Claude Code sends the effort in an empty system message that only carries
  `output_config`, with the switch set too.
- `prefix_delta` is a record of Claude Code 2.1.321 and is not documented.
  The change that uses it needs a recorded test that fails when a runtime update
  renders it differently.

Not explored: `systemPrompt.snapshot`, which JP sets to `false`.
Claude Code has a `prompt_snapshot` record that holds a session's system prompt
and tool descriptions and is read back on resume, and that option appears to
turn it on.
Whether it keeps `tools` unchanged across a tool change is untested.

-----

- **From**: jp
- **Date**: 2026-12-18T21:31:56Z

`-mid_conv_system` is removed from `CONTEXT_SWITCHES` (`acp/options.rs`), ahead
of the directive records.
Nothing in the directive work depends on the order: T-1va4c21#8 tied the two
together only to avoid recording the cassettes for a change with no visible
effect.

-----

- **From**: jp
- **Date**: 2026-12-19T05:18:27Z

The 21 cassettes that held the variable were recorded without it on 2026-12-19
(`claude-agent-acp` 0.102.0, Claude Code 2.1.321).

## The cross-turn read is one token short

`a_follow_up_turn_reads_the_previous_turn_from_cache` (Sonnet 5.5): turn 1 wrote
750 tokens, turn 2 read 749 and wrote 17.
The test asserted `read >= cached` and failed on that token.

The API counts a request that ends with a system message as one token longer
than the same messages followed by an assistant text block.
Probed on 2026-12-19 on Sonnet 5.5, one run per row.
A first turn of one request ended on the `# Environment` system message.
Each row is a request sent after it, in a connection of its own:

| Request, after the first turn's messages             | First turn wrote | Read  | Wrote |
| ---------------------------------------------------- | ---------------- | ----- | ----- |
| Nothing: the first turn again                        | 1,292            | 1,292 | 0     |
| Reply `INV-1042`, a prompt                           | 1,292            | 1,291 | 17    |
| The same reply after a space, a prompt               | 1,292            | 1,291 | 18    |
| The same reply after two newlines, a prompt          | 1,292            | 1,291 | 18    |
| Reply `(INV-1042)`, a prompt                         | 1,292            | 1,291 | 19    |
| Reply `The active invoice ID is INV-1042.`, a prompt | 1,292            | 1,291 | 26    |
| A tool call, its result, reply `INV-1042`, a prompt  | 1,720            | 1,720 | 60    |
| Reply `INV-1042`, a prompt, with the same tool       | 1,720            | 1,719 | 17    |

JP wrote the replies and the tool call into the transcript, so the rows differ
only in what follows the system message.

- **The cache entry is intact.** The unchanged request reads all of it.
- **Only the kind of block after the system message matters.** Text leaves one
  token unread, whatever it starts with: 14 of 14, counting seven runs on
  2026-12-18 (T-1va4c21#5, T-1va4c21#7) and the recording above.
  A tool call leaves zero tokens unread (one run), as does a thinking block (six
  of six on 2026-12-18 across Fable 5.2, Opus 5.5, and Sonnet 5.5).
- **The token is not counted elsewhere.** The reply `INV-1042` and a prompt are
  written as 17 tokens here, and as 17 after a request that ends on a user
  message (2026-12-18, switch set: 8,513 read, 17 written).
  The request as a whole is one token smaller.
- **Claude Code is not involved.** The API-key requests of T-1va4c21#4 show the
  same token: 14,408 written and 14,407 read, on Fable 5.2 with text replies.

Not known: whether the token is absent from what the model reads, or only from
the count.

JP cannot avoid the token, and it is unread once per conversation.
The test allows one unread token (`UNREAD_BOUNDARY_TOKENS`).
A request that JP fails to reproduce leaves at least one content block unread.
In a run on 2026-12-18 whose record changed the text of the `# Environment`
message, the next turn read 8,159 of 8,474 tokens.

## Connection drops recover as before

The three cut-off recordings passed their assertions.
`turn_after_a_cut_off_reasoned_text` matched its previous outline.
The other two differed in wording and included an extra `prompt_suggestion`
message at the end.

That message does not come from the switch.
The adapter enables Claude Code's `promptSuggestions` unless the client passes
`false`, which causes Claude Code to spend a model request after each turn
predicting the next user prompt.
It skips the prediction while the account's limit status is anything but
`allowed`.
The earlier recordings were made at `allowed_warning` (98% of the weekly limit),
and these at `allowed`.

The session options now send `promptSuggestions: false` (`acp/options.rs`).
In the cassettes recorded with it, no connection holds a `prompt_suggestion`
message, and the two outlines end as they did before.
The cross-turn test read 752 of 753 tokens.

[mid-conversation system messages]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
