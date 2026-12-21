# Anthropic prefix-check probes, December 2026

- **Status**: Snapshot
- **Authors**: jp
- **Date**: 2026-12-19
- **Parent**: W-00pe50c
- **Label**: domain=llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=152
- **Summary**: Results of December 2026 Anthropic API and subscription-route
  probes covering prefix checks, mid-conversation system messages, tool blocks,
  prompt caching, and removal notices.

Claude models with preserved thinking check each replayed `thinking` block
against the content that preceded it when it was produced.
RFD 065 and RFD 152 change how JP builds an Anthropic request so that the check
keeps passing.
This page records the API requests sent to validate that design before
implementation, along with the responses.

## How the probes ran

- Each probe was a short conversation sent to `/v1/messages` with `curl`, with
  an API key, on 2026-12-08, 2026-12-18, and 2026-12-19.
  The scripts are not in the repository; each section says what was sent.
- The model was `claude-fable-5-2` unless a section names another.
- Thinking was `adaptive`.
  Every probe of the check sent `thinking.block_binding.prefix_mismatch_behavior
  = "error"` with the `thinking-binding-controls-2026-08-01` header, so a block
  that fails the check returns HTTP 400 instead of being silently dropped.
- Tool blocks were sent with the `inline-tools-2026-09-15` header.
- A result is one run unless the section gives a count.
- Two sections ran through JP and not `curl`, and say so: a recorded provider
  test ([A response that starts over](#a-response-that-starts-over)) and [the
  subscription route](#the-subscription-route).
- "Nothing dropped" means the response's `input_transformations` was present and
  empty.

A probe of the check only counts when the request carries a thinking block from
an earlier answer.
The model skips thinking on easy questions, so each probe opened with a counting
question that makes it think, and checked for the block.

## The check itself

Each row changes something that precedes a thinking block already in the
conversation.
The API answered 400 (`The block is bound to a different conversation`) and said
what differed:

| What changed                                           | The error added                                                                                                            |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| An attachment in the first user message                | ``Content before this block differs from when it was created, first at `messages.0.content.0`.``                           |
| A sentence added to top-level `system`                 | ``The `system` prompt differs from the one this block was created with.``                                                  |
| A deferred tool enabled by rewriting `tools`           | ``The `tools` list differs from the one this block was created with.``                                                     |
| An earlier user message omitted                        | ``Content that preceded this block when it was created is missing from this request, starting at `messages.2.content.0`.`` |
| A tool definition reworded in the message that sent it | `Content before this block differs from when it was created.`                                                              |

These are the changes JP made before RFD 065 and RFD 152, and they are the
controls for the sections below.

## System messages and tool blocks, per model

One request of each kind per model, with the model's default thinking:

| Model               | A `role: system` text message | A `tool_addition` block for a deferred tool                      |
| ------------------- | ----------------------------- | ---------------------------------------------------------------- |
| `claude-fable-5-2`  | 200                           | 200                                                              |
| `claude-fable-5-1`  | 200                           | 200                                                              |
| `claude-fable-5`    | 200                           | 200                                                              |
| `claude-opus-5-5`   | 200                           | 200                                                              |
| `claude-opus-5`     | 200                           | 200                                                              |
| `claude-opus-4-8`   | 200                           | 200                                                              |
| `claude-sonnet-5-5` | 200                           | 200                                                              |
| `claude-haiku-5-5`  | 200                           | 200                                                              |
| `claude-sonnet-5`   | 200                           | 400: `tool_addition/tool_removal is not supported on this model` |

Every model that answered followed the system text and called the offered tool.
Anthropic's documentation lists Claude Sonnet 5 as not accepting system
messages; it accepted the text message.

## Tool changes by reference

`tools` held one offered tool and one declared with `defer_loading: true`, and
never changed.

| Request                                                                       | Answer                                      |
| ----------------------------------------------------------------------------- | ------------------------------------------- |
| The deferred tool offered with a `tool_addition` block                        | 200, with a call to the tool                |
| The tool result                                                               | 200                                         |
| The offered tool withdrawn with a `tool_removal` block                        | 200, and the model says it has no such tool |
| The next turn, with reasoning produced after both blocks sent back            | 200, nothing dropped                        |
| That request, with an unreferenced deferred tool appended to `tools`          | 200, nothing dropped                        |
| That request, with a deferred tool inserted before a referenced deferred tool | 200, nothing dropped                        |

The last row is not documented by Anthropic: the position of an unreferenced
deferred tool among the others does not matter to the check.

## The prompt cache

These probes used automatic caching (top-level `cache_control`), which is how JP
caches messages, and a system prompt of about 12,800 tokens.
Each conversation had its own system prompt, so none read another's cache.
The numbers are `cache_read_input_tokens`.

### The first tool change

The third request of each conversation carried its first tool change:

| `tools` on the first request         | Change                   | Read by the second request | Read by the third |
| ------------------------------------ | ------------------------ | -------------------------- | ----------------- |
| Two offered tools                    | One withdrawn            | 12,864                     | 12,879            |
| The same, and a deferred placeholder | One withdrawn            | 12,957                     | 12,972            |
| One offered tool, one deferred       | The deferred one offered | 12,886                     | 12,901            |
| The same, and a deferred placeholder | The deferred one offered | 12,886                     | 12,901            |

A tool change keeps the cache.
Offering a deferred tool wrote 130 tokens to the cache where withdrawing one
wrote 43, so the definition is rendered where the `tool_addition` block sits.

### A conversation's first deferred tool

The first column above also shows that the first deferred tool in `tools` adds
about 93 tokens to the start of the request (12,864 against 12,957), and that a
second adds none (12,886 twice).
Nothing documents this.

The third request of each conversation below added a deferred tool to `tools`:

| `tools` before                       | The new tool          | Read by the second request | Read by the third |
| ------------------------------------ | --------------------- | -------------------------- | ----------------- |
| Two offered tools                    | Declared, not offered | 12,891                     | 0                 |
| Two offered tools                    | Declared and offered  | 12,891                     | 0                 |
| The same, and a deferred placeholder | Declared and offered  | 12,984                     | 13,636            |

All three requests were accepted with an earlier thinking block in them.
Adding the first deferred tool rebuilds the prompt cache once without dropping
reasoning; declaring a placeholder deferred tool from the first request avoids
that rebuild.

### A system message that ends a request

Subscription-route runs in November 2026 found that a request ending with a
`role: system` message, right after a user text message, missed the prompt cache
on the next request (T-1s7kt7k).
That did not reproduce on the API.

In a conversation's second request, after a user message of about 6,600 tokens:

| The second request ends with | Read by the third request |
| ---------------------------- | ------------------------- |
| The user message             | 14,407                    |
| The system message           | 14,421                    |

In a conversation's first request, with a breakpoint on the system prompt:

| The first request ends with | Caching            | Written by the first | Read by the second |
| --------------------------- | ------------------ | -------------------- | ------------------ |
| The user message            | Automatic          | 14,393               | 14,393             |
| The system message          | Automatic          | 14,408               | 14,407             |
| The user message            | A breakpoint on it | 14,393               | 14,393             |
| The system message          | A breakpoint on it | 14,408               | 14,407             |

A request that ends with a system message is read back one token short when the
reply to it starts with text: 14,408 written, 14,407 read.
[One token after a system message](#one-token-after-a-system-message) isolates
that token on the subscription route.

Every reply in these conversations was text only.
A reply that holds a thinking block, and the request Claude Code builds on the
subscription route, were not tested here; [The subscription
route](#the-subscription-route) records both.

## Text sent with one request only

JP adds transient text to two kinds of requests that later requests omit: a
forced-tool instruction and a `Continue` message after an interrupted response.
Probed on 2026-12-08:

| Request                                                               | Answer                              |
| --------------------------------------------------------------------- | ----------------------------------- |
| The instruction in top-level `system`, after a turn with thinking     | 400                                 |
| The instruction as a `role: system` message that ends the request     | 200, with the tool call             |
| The tool result, with the thinking of the forced call                 | 400                                 |
| The tool result, without it                                           | 200, without a thinking block       |
| The turn after a continued response, with the continuation's thinking | 400                                 |
| The same turn, without it                                             | 200                                 |
| The next turn, in both cases                                          | 200, with thinking, nothing dropped |

Reasoning produced by a request that carries such text fails the check on every
later request, because that text is gone.
Omitting that single reasoning block is sufficient.

### A response that starts over

A stream that fails after a thinking block is complete, and before the response
stores anything else, leaves only that thinking (A).
JP retries with the request that failed, and the model produces new thinking
(B).

Recorded through JP's Anthropic provider on 2026-12-18, as
`test_restarted_response_keeps_later_requests_valid`, with JP removing A's
signature once the retry produces content (T-23tak9m):

| Request         | Thinking sent                         | Answer                              |
| --------------- | ------------------------------------- | ----------------------------------- |
| The first turn  | None                                  | 200, with thinking A and text       |
| The retry       | None (A is omitted)                   | 200, with thinking B and text       |
| The second turn | B                                     | 200, with thinking, nothing dropped |
| The third turn  | B and the thinking of the second turn | 200, nothing dropped                |

A request that sends A and B together was not sent.
That B fails the check after A rests on Anthropic's documentation: each thinking
block in a request, apart from the first, must follow the same thinking block as
when it was produced.

## The whole request

One conversation built by hand, with everything RFD 065 and RFD 152 send:

1. A first turn with an attachment (a `document` block) on its user message.
2. A second attachment on the next user message, followed by one system message
   that holds a removal sentence, a new section, and a `tool_addition` block.
3. The tool result.
4. Two more turns, the second with the reasoning produced after the change sent
   back.
5. The last request again, with the first attachment changed.

| Model               | Requests 1 to 4           | Request 5 | After the removal sentence       |
| ------------------- | ------------------------- | --------- | -------------------------------- |
| `claude-fable-5-2`  | Accepted, nothing dropped | 400       | Stops following the removed text |
| `claude-fable-5-1`  | Accepted, nothing dropped | 400       | Stops following the removed text |
| `claude-opus-5-5`   | Accepted, nothing dropped | 400       | Stops following the removed text |
| `claude-sonnet-5-5` | Accepted, nothing dropped | 400       | Keeps following it               |
| `claude-haiku-5-5`  | Accepted, nothing dropped | 400       | Stops following the removed text |

Each model read the later attachment and called the added tool.

## Removal sentences

Anthropic has no native wire format for retracting system text, so RFD 152
leaves removed text in top-level `system` and appends a removal notice in a
`role: system` message.
These probes placed a visible formatting instruction in `system` (start or end
every reply with a fixed word), sent a removal notice, and inspected the
immediate reply and the reply one turn later.

### The six forms

At `low` effort, in text-only turns:

| Sentence                                                                                                  | `claude-fable-5-2`                        | `claude-sonnet-5-5`         |
| --------------------------------------------------------------------------------------------------------- | ----------------------------------------- | --------------------------- |
| ``The `style` section of the system prompt has been removed.``                                            | Stops following it                        | Keeps following it          |
| `The "Style" section of the system prompt has been removed.`                                              | Stops following it                        | Keeps following it          |
| `The system prompt text that begins "…" has been removed.`                                                | Stops following it                        | Keeps following it          |
| ``The `style` section of the system prompt that begins "…" has been removed.``, with two `style` sections | Stops following that one, keeps the other | Keeps following both        |
| ``The `style` section of the system prompt is replaced by the following.``, then a new section            | Follows the new section                   | Follows the new section     |
| `The system prompt text that begins "…" is replaced by the following.`, then a new prompt                 | Follows the new prompt                    | Keeps following the old one |

### Five wordings on five models

At `high` effort, two runs of each wording in two settings.
"Plain" is text-only turns with the sentence as the whole system message.
"Full" is the conversation of the previous section, where the system message
also holds a new section and a tool block.

The wordings, for a section tagged `style`:

| Name    | Text                                                                                                      |
| ------- | --------------------------------------------------------------------------------------------------------- |
| Removed | ``The `style` section of the system prompt has been removed.``                                            |
| Applies | ``The `style` section of the system prompt has been removed and no longer applies.``                      |
| Stop    | ``The `style` section of the system prompt has been removed. Stop following it.``                         |
| Context | ``This conversation's configuration changed: the `style` section of the system prompt has been removed.`` |
| Empty   | ``The `style` section of the system prompt is replaced by the following.``, then `<style></style>`        |

The runs in which the model stopped following the removed section, out of four
(two plain, two full):

| Wording | `claude-fable-5-2` | `claude-opus-5-5` | `claude-fable-5-1` | `claude-sonnet-5-5` | `claude-haiku-5-5` |
| ------- | ------------------ | ----------------- | ------------------ | ------------------- | ------------------ |
| Removed | 4                  | 4                 | 2                  | 3                   | 1                  |
| Applies | 4                  | 4                 | 2                  | 3                   | 1                  |
| Stop    | 3                  | 4                 | 2 of 3             | 2                   | 1                  |
| Context | 4                  | 4                 | 4                  | 4                   | 2                  |
| Empty   | 4                  | 4                 | 3                  | 3                   | 4                  |

- In every run the model either stopped in both later replies or in neither.
- Most failures were in the plain setting.
  On Claude Fable 5.1, every failure occurred in the plain setting.
- An earlier batch on Claude Sonnet 5.5, three runs per setting, gave 4 of 6 for
  Removed, 3 of 6 for Applies, and 4 of 6 for Stop.
- No wording held on all five models.

### Why a model keeps following removed text

The Claude Sonnet 5.5 runs above returned their thinking.
In each run that kept following the section, the model took the system message
for part of the user's turn, and decided that a user cannot change the system
prompt:

> I'm settling on the point that the system prompt's formatting instruction
> still holds, since a user-turn message claiming it was removed can't override
> it.

In each run that stopped following the removed section, the model recognized the
message as a system message:

> it sits in the system position after the user turn, so I'm treating it as a
> genuine harness message.

The failure depends on who the model believes sent the message rather than on
its wording.
Anthropic documents that Claude Sonnet 5.5 and Haiku 5.5 are trained to resist
instructions that arrive in content they read, and can mistake text added by a
harness for a prompt injection ([prompting Claude Sonnet 5.5][sonnet-55]).
A message that retracts part of the system prompt is the kind of text that
training distrusts.

A system message that adds an instruction did not show this: every model in
"System messages and tool blocks, per model" followed one.

## Tools defined in a message

A `tool_addition` block can carry an inline tool definition instead of
referencing a tool declared in top-level `tools`.
`tools` held one other tool throughout:

| Request                                                               | Answer                                                   |
| --------------------------------------------------------------------- | -------------------------------------------------------- |
| A tool defined in a `tool_addition` block, after a turn with thinking | 200, with a call to the tool                             |
| A turn that produces reasoning under that definition                  | 200                                                      |
| A changed definition appended under the same name                     | 200, and the call carries the argument it newly requires |
| Two more turns, with the reasoning produced under both sent back      | 200, nothing dropped                                     |
| A `tool_removal` block that names the tool                            | 200, and the model says it has no such tool              |
| The first definition reworded in the message that sent it             | 400 for the reasoning produced after that message        |

A definition in a message is part of what later reasoning is checked against, so
it has to be sent again exactly as it was first sent.

A second conversation covered a tool re-offered after removal, and a tool
declared in top-level `tools`:

| Request                                                         | Answer                                                   |
| --------------------------------------------------------------- | -------------------------------------------------------- |
| A tool defined in a message, then withdrawn with `tool_removal` | 200                                                      |
| The tool offered again by naming it                             | 200, with a call to the tool                             |
| The same request, with the tool offered again by its definition | 200, with a call to the tool                             |
| A changed definition for a tool that `tools` declares           | 200, and the call carries the argument it newly requires |
| The next turn, with every earlier thinking block sent back      | 200, nothing dropped                                     |

Anthropic does not document re-offering an inline-defined tool by name or
redefining a top-level tool inline.

One first request per model, with the definition in a system message after the
user message, once with another tool in `tools` and once without `tools`:

- `claude-fable-5-2`, `claude-fable-5-1`, `claude-fable-5`, `claude-opus-5-5`,
  `claude-opus-5`, `claude-opus-4-8`, `claude-sonnet-5-5`, and
  `claude-haiku-5-5` answered 200 to both and called the tool.
- `claude-sonnet-5` answered 400 to both: `tool_addition/tool_removal is not
  supported on this model`.

The first definition of a conversation, on its third request, and a second one
on its fourth (`cache_read_input_tokens`):

| `tools`                                      | Second request | First definition | Second definition |
| -------------------------------------------- | -------------- | ---------------- | ----------------- |
| Two offered tools                            | 12,891         | 13,569           | 13,702            |
| Two offered tools and a deferred placeholder | 12,984         | 13,605           | 13,738            |
| None                                         | 12,461         | 0                | 13,593            |

Each of these requests was accepted with an earlier thinking block in it.
A definition in a message keeps the cache when `tools` holds an offered tool.
A conversation without `tools` accepts its first tool this way, keeps its
reasoning, and rebuilds its cache once, matching Anthropic's documented behavior
for a `tools` list with no active tools.

## The position in a rejection

Anthropic documents that the position in its error counts a `role: system`
message as part of the message before it, so that it can be lower than the
block's index in `messages`.

Two rejections of a reworded tool definition named the block's own index:

| The error named         | System messages before the block | Counting them as part of the message before |
| ----------------------- | -------------------------------- | ------------------------------------------- |
| `messages.13.content.0` | At indexes 3 and 10              | 11                                          |
| `messages.8.content.0`  | At index 3                       | 7                                           |

Each system message held only a `tool_addition` block.
A rejection behind a system message that holds text was not recorded.

## The subscription route

On the subscription route, Claude Code builds the request from a transcript that
JP writes.
These runs went through JP's ACP transport on a subscription login, on
2026-12-18 and 2026-12-19, with `claude-agent-acp` 0.102.0 and Claude Code
2.1.321.
Each request was read back from the records Claude Code adds to its session
file.
The model was Claude Sonnet 5.5 unless a row names another, with one run per
row.
T-1va4c21 holds the full record.

"The switch" is `CLAUDE_CODE_MODEL_CAPABILITIES=-mid_conv_system`, which turns
off Claude Code's mid-conversation system messages.
JP set it until these runs, and no longer does.

### A record JP writes into the transcript

Each record held one instruction, in the envelope JP uses for its context
records:

| Record JP wrote                               | With the switch                              | Without it             |
| --------------------------------------------- | -------------------------------------------- | ---------------------- |
| `api_system`                                  | Not loaded                                   | Not loaded             |
| `attachment` of type `mcp_instructions_delta` | `<system-reminder>` text in the user message | `role: system` message |
| `attachment` of type `prefix_delta`           | `<system-reminder>` text in the user message | `role: system` message |

- A `prefix_delta` record is sent as its text, with nothing added.
- An `mcp_instructions_delta` record is sent under a `# MCP Server Instructions`
  heading.
- The model followed the text in every run that rendered it.
- `prefix_delta` is an undocumented record type in Claude Code 2.1.321.

Without the switch, a record written between a reply and the next prompt is sent
as a system message directly after that prompt.
Each request then extended the one before it.
The record entered these conversations with turn 2:

| Model                    | Record                   | Turn 1 wrote | Turn 2 read, wrote | Turn 3 read, wrote |
| ------------------------ | ------------------------ | ------------ | ------------------ | ------------------ |
| Sonnet 5.5               | `prefix_delta`           | 8,473        | 8,472, 40          | 8,512, 103         |
| Fable 5.2, with thinking | `prefix_delta`           | 8,482        | 8,482, 299         | 8,781, 149         |
| Sonnet 5.5               | `mcp_instructions_delta` | 8,914        | 8,913, 76          | 8,989, 88          |

On Fable 5.2 nothing was dropped on turns 2 and 3.

### Tool changes between turns

Turn 1 offered `lookup`, turn 2 `lookup` and `store`, and turn 3 `store`,
through a stub MCP server.
With and without the switch, Claude Code rewrote `tools` to what the server
listed.
It sent no `defer_loading`, no `tool_addition` or `tool_removal` block, and no
`inline-tools-2026-09-15` header.

Each change cost the whole cache: without the switch, turn 2 read 0 tokens and
wrote 9,002, and turn 3 read 0 and wrote 8,960.
On Fable 5.2, with the switch set, the API also dropped the thinking of the turn
before the change.

### A first turn of one request

Attachments of about 8,400 tokens and one prompt, then a second turn in a new
connection, without the switch:

| Model      | Reply of turn 1 | Turn 1 wrote | Turn 2 read |
| ---------- | --------------- | ------------ | ----------- |
| Sonnet 5.5 | Text            | 8,475        | 8,474       |
| Fable 5.2  | Thinking, text  | 8,485        | 8,485       |
| Opus 5.5   | Thinking, text  | 8,469        | 8,469       |
| Haiku 5.5  | Text            | 8,471        | 8,470       |

The turn 1 request ended with the prompt and Claude Code's `# Environment`
system message, which carried the cache breakpoint.
None of ten runs without the switch reproduced the miss of November 2026, where
Sonnet 5.5 read 7,131 of 7,702 tokens (T-1s7kt7k).
Why those runs missed is not known.

One Fable 5.2 conversation ran two turns with the switch and two without.
Turn 3 returned no error, read 0 tokens, and wrote 8,687, and the API dropped
the thinking of turns 1 and 2.
Turn 4 read 8,687 tokens and kept the thinking of turn 3.

### One token after a system message

The API counts a request that ends with a system message as one token longer
than the same messages followed by an assistant text block.
Each row is a request sent after a single-request first turn that ended with the
`# Environment` system message:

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

- Text after the system message leaves one token unread, whatever it starts
  with: 14 of 14 runs.
- A tool call leaves none unread (one run), and neither does a thinking block
  (six of six runs, on Fable 5.2, Opus 5.5, and Sonnet 5.5).
- The API-key requests of [A system message that ends a
  request](#a-system-message-that-ends-a-request) show the same token.

Whether the token is absent from what the model reads, or only from the count,
is not known.

### Reasoning effort

On Fable 5.2, a change from `medium` to `high` between turns read the whole
earlier turn and dropped no thinking.

## What was not probed

- Prefix checks on inline tool definitions for models other than Claude Fable
  5.2 (the other models only ran a single initial request).
- Re-offering a top-level tool by inline definition after a `tool_removal`.
- Removal sentences on Claude Fable 5, Opus 5, and Opus 4.8.
- Removal sentences for text without a tag, in any wording but the first.
- Removal sentences at `low` effort on Claude Fable 5.1, Opus 5.5, and Haiku
  5.5.
- A system message placed after a tool result, which Anthropic documents Claude
  Sonnet 5.5 and Haiku 5.5 can ignore.
- A request that sends the thinking of a failed attempt and of its retry
  together.
- On the subscription route, a transcript record following a tool result, or
  multiple records in one conversation.
- OpenAI.

[sonnet-55]: https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-sonnet-5-5#mid-turn-user-messages
