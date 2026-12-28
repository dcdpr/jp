# RFD 155: Google Subscription Queries via Antigravity ACP

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-16
- **Extends**: [RFD 110]
- **Summary**: Serves Google AI plan subscriptions by driving a pinned
  Antigravity CLI over ACP with JP's tools and system prompt.

## Summary

The `google` provider gains a subscription flow that runs the unmodified
Antigravity CLI (`agy acp`) as an ACP agent.
Antigravity runs the agent loop and owns a native session; JP supplies its tools
over MCP and its system prompt through Antigravity's prompt extension, and
`events.json` stays the conversation record.
The flow accepts exactly one `agy` version and supports multiple named logins.

## Motivation

Google AI plans include model allowance that JP cannot use.
The `google` provider authenticates with API keys only, and its `auth`
documentation states that a `subscription` entry is a resolution error.

Google's [Antigravity terms], as of December 2026, permit one route for a
third-party tool.
Section 6 allows "running the unmodified Antigravity harness through its
supported interfaces".
It names wrapping the harness "with a third-party user interface (e.g., via
agent client protocol)" and configuring it through "custom agents, MCP servers,
skills, rules, hooks, plugins, or supported prompt extensions".
The same section prohibits "repurposing the Antigravity harness to act as a raw
model proxy for an external agent loop or inference backend".

That prohibition rules out the [RFD 110] approach, where JP rewrites the
runtime's transcript from the `Thread` on every request.
This flow keeps Antigravity as the agent: it holds the history, and JP changes
that history only through ACP.

Google also runs a pilot that lets seven listed applications call Gemini
directly on an Ultra plan ([eligible coding agents]).
JP is not part of this pilot, which ends on January 9, 2027, so this RFD does
not build on it.

The mechanisms of this design were measured in December 2026: on `agy` 1.6.4
against a mock model and with an API key, and on 1.5.32 with a Google AI Pro
subscription.
[W-0rhnyj1] lists the checks, their results, and the version each result comes
from, and [Risks and Open Questions](#risks-and-open-questions) lists what the
runs did not cover.

This RFD is on hold.
Google suspended the author's account from Antigravity while this flow was being
tested, and [Risks and Open Questions](#risks-and-open-questions) gives the
conditions for resuming.

## Design

### User interface and setup

```sh
jp provider llm auth login google --name personal
jp q -n --auth sub -m google/gemini-4-neon "Review this change."
```

Sign-in runs Antigravity's own terminal flow: it prints a Google URL, and the
user pastes back the code shown in the browser.
JP stores the login in a directory it owns and never reads the token.

```toml
[providers.llm.google]
auth = ["subscription:personal", "api_key"]
```

- `subscription:<name>` selects a registered login.
- `subscription` selects the only registered Google login, and returns an error
  when there are zero or multiple logins.
- `api_key` entries are unaffected and do not require `agy`.

The flow requires `agy` 1.6.4; [Version pinning](#version-pinning) covers how
other versions are handled.
Model IDs do not change, and reasoning effort maps to Antigravity's thinking
level.

What behaves differently from the `google` API-key path:

| Feature                                                                           | On this flow                                 |
| --------------------------------------------------------------------------------- | -------------------------------------------- |
| `--replay`, `--fork`, `jp conversation edit`, switching provider mid-conversation | Work; see [History](#history).               |
| `--schema`, titles, Turn summaries                                                | Best effort, through a result tool.          |
| `tool_choice`                                                                     | Best effort.                                 |
| `max_tokens`, sampling parameters, cache policy                                   | Ignored with a warning.                      |
| A tool result over 49,152 bytes                                                   | Truncated to that size; see [Tools](#tools). |
| A binary attachment over 20 MiB, or not an image, audio, video, or PDF            | Rejected before it is sent.                  |
| Orchestrator and third-party models in the plan's catalog                         | Not offered.                                 |

### Provider boundaries

```text
google provider
  +-- api_key ---------> existing Gemini API implementation
  +-- subscription ----> Antigravity integration
                           +-- ACP client and process lifecycle (shared with anthropic)
                           +-- login directory: agent file, MCP configuration, hooks
                           +-- native session selection and carry-over
```

The provider-agnostic ACP client code under `provider::anthropic::acp` moves to
a shared module used by both providers: `rpc`, `process`, `cassette`, and the
ACP message types in `schema`.
Transcript encoding, SDK options, and SDK message handling stay with
`anthropic`.

Two interfaces change:

- `get_provider` passes the provider the **bridge command**, which connects
  Antigravity to the endpoint named in its environment.
  Antigravity runs it as a stdio MCP server and as a hook command.
  `QueryContext` cannot carry the command, because titles, Turn summaries, and
  inquiries reach the provider without a `QueryContext`.
- `ToolExecution::Agent` pairs a tool call with its MCP request through a
  correlation key.
  Antigravity omits that key, so `ToolExecution::Agent` gains a mode that pairs
  calls in order.

### The Antigravity process

Each provider request starts one `agy acp` process, as in [RFD 110]:

```sh
agy acp --gemini-dir <login directory>/.gemini --agent jp
```

The `.gemini` subdirectory inside the login directory is the **Antigravity
directory** for that login.
It matches the directory name and path Antigravity expects under a home
directory, which lets JP run `agy conversations` against it (see
[History](#history)).

JP sets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`,
`AGY_CLI_DISABLE_AUTO_UPDATE=true`, `AGY_CLI_AUTO_COMPACT_OVERRIDE=100%` (see
[Context limit](#context-limit)), and the environment variable that names the
MCP endpoint for the request.
It removes `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GEMINI_BASE_URL`,
`GOOGLE_GENAI_USE_VERTEXAI`, `AGY_ADC_AUTH`, and `AGY_LLM_GATEWAY_*`, so an
ambient setting cannot redirect the request to another billing source.
JP sets an empty directory it owns as both the process working directory and the
`cwd` of every `session/new` and `session/fork`.
It never passes the workspace root and sends no `additionalDirectories`.
Antigravity loads hooks, MCP servers, plugins, agents, and rules from a
workspace's `.agents/` directory, so a repository that commits them for its own
Antigravity users would execute them outside JP's tool policy.
JP's tools reach the workspace through MCP, and the agent has no file tools, so
Antigravity needs no access to the workspace.
Workspace isolation is a requirement, and every accepted `agy` version has to
pass a check for it (M18 in the [mock tier] of [W-0rhnyj1]).
The check runs `agy` on a workspace whose `.agents/` directory holds hooks, an
MCP server, a plugin, an agent, a rule, and a skill.
With either the process working directory or the session `cwd` inside that
workspace, Antigravity starts the hooks, MCP servers, and plugin; with both set
to the empty directory, it loads none of them.

Before each run JP writes four files into the Antigravity directory:

- `config/agents/jp/agent.md`: a custom agent with `excludeDefaultComponents:
  true`, `tools: []`, and a body that holds Antigravity's identity text
  unchanged.
- `config/mcp_config.json`: one stdio server named `jp` that runs the bridge
  command, with `timeoutSeconds: -1`.
- `config/hooks.json`: three hooks that run the bridge command (see
  [Hooks](#hooks)).
- `antigravity-cli/settings.json`: `useG1Credits: false`, so a Turn does not
  spend purchased AI credits once the plan's quota runs out.

The files are the same for every query on the login.
JP writes them while it holds the start lock described under [Tools](#tools),
and replaces a file only when its content differs, so a process that is starting
never reads a half-written file.

With that agent, Antigravity sends a system instruction consisting of its
identity block followed by JP's appended prompt.
The declared tools are JP's plus three built-ins that the agent file cannot
remove: `list_resources` and `read_resource`, which only reach JP's own MCP
server, and `manage_task`, which has no task to manage.
Because they are not JP's tools, a hook denies every call to them and returns an
error stating that the tool is not available.
JP ignores the ACP updates for those calls, so they are neither shown nor
recorded.
A one-Turn history costs about 1,000 input tokens per model request this way.
Antigravity's default agent declares 17 built-in tools, and its system
instruction and tool declarations total about 51,000 characters on 1.6.4.
Antigravity also titles each new session with one request to a small model; a
fork adds none.

Neither the [Antigravity terms] nor the [Antigravity custom agents]
documentation requires the identity text.
The terms name custom agents among the supported ways to configure the harness,
and the documentation describes `excludeDefaultComponents` as omitting the
default system prompt sections.
Whether the plan backend requires the identity text is unmeasured, because no
run has tested the custom agent with an empty body against it.
JP keeps the identity text until a subscription-tier run confirms the agent
works without it, and then drops the text together with its per-version constant
and qualification check.

After opening a session, JP requires `_meta.antigravity.tier` in the response.
Antigravity returns it for a plan login and omits it under an API key, so a
request under an API key or another non-plan sign-in fails before a prompt is
sent.
The tier shows which login is in use, not whether a Turn spends purchased
credits; the settings file above covers that.

JP then sets three options on every session open, because a new or forked
session starts on Antigravity's defaults:

- `model`: the option for the requested model ID.
  If the login does not offer that model, the request fails with an error naming
  the Gemini models it does offer.
  JP does not substitute another model, as on the Anthropic ACP flow.
- `thought_level`: the configured reasoning effort, clamped to the nearest level
  the session offers for the model, as JP clamps an effort for any model with
  reasoning levels.
  When the session offers no levels for the model, JP omits `thought_level`.
- `mode`: `default`, in which Antigravity asks before edits and commands.
  `accept-edits` and `auto` approve some of them without asking, and `plan`
  makes Antigravity plan before it acts ([Antigravity ACP documentation]).

### System prompt

JP's resolved system prompt goes in `_meta.antigravity.systemPrompt.append` on
every session open.
Antigravity does not persist this value between processes, so each query runs on
the system prompt JP resolved for that query, as it does on other providers.
A forced `tool_choice` adds one sentence naming the tool; `none` omits all MCP
Host tools for that request.

### Tools

JP's tools reach Antigravity through the stdio server in
`config/mcp_config.json`, not through `mcpServers` on the session.
Antigravity aborts a tool call on a session-supplied server after 180 seconds
and ignores any timeout set on that entry, while a config-file server accepts
`timeoutSeconds: -1`.
JP's approval prompt runs inside the tool call ([RFD 109]), so that timeout
would abort any call that takes the user more than three minutes to approve.
The configuration file is identical for every query, because the bridge reads
the MCP endpoint for the request from an environment variable.
The provider serves that endpoint and passes the MCP Host's tools through it
(see [Structured output and auxiliary
requests](#structured-output-and-auxiliary-requests)).

#### Declaration

JP marks tools `antigravity/alwaysLoad` through `Provider::mcp_tool_metadata`,
and Antigravity declares each marked tool to the model as the function
`mcp_jp_<tool>`.
Antigravity does not declare unmarked tools individually.
Instead, it declares one `call_mcp_tool` function that invokes any unmarked tool
by server name, tool name, and arguments.
JP marks every tool that fits within the declaration budget.

#### Gate

Antigravity does not wait for config-file servers before accepting a prompt, and
nothing over ACP confirms that it has registered a server's tools.
Antigravity does write a schema file for every listed tool under
`antigravity-cli/mcp/jp/` in the Antigravity directory, the cache its
documentation describes for lazy loading.
JP deletes that directory before starting `agy`, and sends the prompt only once
a file exists for every tool it listed.

Every `agy` process on a login shares that directory, so JP holds a lock on the
login directory from the deletion until the gate opens.
Queries on one login start one at a time, and time spent waiting for the lock
does not count against the gate timeout.
If the files do not appear within that timeout, the Turn fails with an error
that names the bridge; JP never sends the prompt without its tools.

JP releases the lock once the gate opens, so a subsequent query can delete the
directory while the first process is still running.
A running process neither reads nor writes the schema files once its tools are
registered.
In test runs with two concurrent processes and with ten processes that each
forked a session and ran a Turn at once, every process kept its tools and
completed its Turn even after later starts deleted the directory, and none wrote
a schema file after its gate opened.
Starting a process holds the lock for about 0.4 seconds, so ten queries that
start together wait up to four seconds.
The gate cannot be skipped.
Of eight prompts sent as soon as their session opened, four declared none of 40
listed tools.
On 1.5.32, waiting for the bridge to write the `tools/list` reply was not enough
either: a prompt sent right after that reply declared none of JP's tools in 5 of
16 runs.

#### Budget

Antigravity declares marked tools up to a customization budget, which the
[Antigravity changelog] gives as 20,000 tokens, and silently drops the rest.
On 1.6.4, measurements put that budget at 60,000 bytes of JSON declarations
(three bytes per token), counting each tool's name, description, and input
schema.
In four test lists of 60 tools, the declared tools totaled between 58,673 and
59,632 bytes, and one more tool would have exceeded 60,000 bytes in each case,
whether the bytes came from descriptions or input schemas.
Antigravity kept the smallest declarations.

JP selects the declared tools itself so Antigravity drops nothing.
It marks the tools with the smallest declarations first until their combined
size reaches 55,000 bytes.
Each tool's listed description comes from its configured `summary`, falling back
to `description` when `summary` is unset.
For structured-output requests, JP always marks the result tool (see [Structured
output and auxiliary requests](#structured-output-and-auxiliary-requests)).

#### Tools over the budget

JP lists the remaining tools unmarked and describes them in a section of the
appended system prompt.
That section gives each tool's name, description, and input schema, and
instructs the model to invoke them through `call_mcp_tool` with the server name
`jp`.
The model then sees every tool on every request, as it does on other providers.
In one API-key run, `gemini-3.8-flash` at low thinking invoked an unmarked tool
described in that section, and the call reached JP's server.
How reliably models do so is unmeasured (see [Risks and Open
Questions](#risks-and-open-questions)).

#### Unknown tools

When Antigravity reports an unknown-tool failure for a tool that JP listed, JP
fails the Turn, because either the budget dropped the tool or Antigravity had
not registered it.

#### Pairing

Antigravity requests permission before each call, naming `mcp_jp_<tool>` and a
call ID, then issues the MCP request without that ID.
For an unmarked tool, the request names `call_mcp_tool`, and its input holds the
tool's name and arguments.
Antigravity executes tool calls within a model step sequentially, even when a
tool is marked read-only, so each MCP request corresponds to the most recently
approved permission request.
JP drops the `toolSummary` argument that Antigravity adds on the ACP side.

#### Permission

JP approves ACP permission requests for its own tools and delegates user
confirmation to the MCP Host.
Requests for any other tool are rejected and fail the Turn.

#### Result size

Antigravity passes up to 10,240 bytes of tool result text to the model intact.
Larger results are replaced with a notice, the start and end of the text, and
the path to a file containing the full output, which the custom agent has no
tool to read.
The limit applies to the combined text of the result: three 10,000-byte text
blocks or a 30,000-byte embedded resource are truncated the same way,
`structuredContent` does not reach the model, and
`_meta.antigravity.mcpMaxOutputBytes` on the session does not raise the limit.

A `PostToolUse` hook restores the full text (see [Hooks](#hooks)).
Antigravity passes up to 49,152 bytes from a hook intact and truncates at 49,153
bytes.
The flow sets `QueryStream::tool_response_ceiling` to 49,152 bytes, so the MCP
Host truncates larger results as it does on any route with a ceiling ([RFD
115]).
The model and `events.json` then hold the same text, and the user sees JP's
truncation notice.

### Hooks

Antigravity runs hook commands from `config/hooks.json` in the Antigravity
directory at fixed points of a Turn ([Antigravity hooks]).
Each hook receives the event as JSON and returns JSON.
JP's hooks all run the bridge command, which forwards the event to the provider
endpoint and writes the response to stdout.
A hook command inherits the environment of its `agy` process, so it finds the
MCP endpoint for the request the same way the MCP bridge does.
The file is the same for every query.

| Event           | Runs for                                               | Provider response                              |
| --------------- | ------------------------------------------------------ | ---------------------------------------------- |
| `PostToolUse`   | JP's tools, called directly or through `call_mcp_tool` | The full result, when Antigravity truncated it |
| `PreToolUse`    | `list_resources`, `read_resource`, and `manage_task`   | A denial with a fixed reason                   |
| `PreInvocation` | Every model request                                    | The remaining parts of a split prompt, once    |

- **Large results.** The `PostToolUse` event identifies the tool call by its ACP
  permission request ID and contains Antigravity's truncated result.
  For results over 10,240 bytes, the provider returns the full text to replace
  the truncated output before the model sees it, including for calls routed
  through `call_mcp_tool`.
  In API-key tests, a model answered from the middle of a 40,000-byte result
  restored by this hook.
  Because Antigravity silently ignores a timed-out hook and passes the truncated
  result to the model without an ACP error, the provider tracks whether the hook
  fetched the pending result and fails the Turn if a model request starts
  without it.
- **Built-in tools.** `PreToolUse` denies `list_resources`, `read_resource`, and
  `manage_task` without raising an ACP permission request; the model receives
  `tool call denied by pre-tool hook` with JP's reason.
- **Long prompts.** `PreInvocation` injects the remaining parts of a split
  prompt (see [Prompt size](#prompt-size)).

### Antigravity commands

Antigravity treats a prompt starting with `/` followed by a built-in command
name as a slash command.
With the custom agent, `agy` 1.6.4 exposes four: `/usage`, `/plan`, `/learn`,
and `/compact`.
It answers a bare `/usage` itself with no model request, adds instructions of
its own to a `/plan` or `/learn` prompt, and compacts the session on `/compact`.
A JP query must not trigger any of these commands, because JP would record the
`/usage` readout as an assistant response, and `/compact` would leave the native
session out of sync with `events.json`.

Antigravity skips leading whitespace when checking for a command, and treats the
prompt as plain text when any other character comes first.
When a query starts with `/` after leading whitespace, JP prepends a zero-width
space (U+200B) before sending it to Antigravity.
`events.json` records the query as the user wrote it.
Because the prefix does not depend on a list of command names, it continues to
work when newer `agy` releases add commands.
With that prefix, `/usage`, `/plan`, `/learn`, and `/compact` each reached the
model as text.
Qualification repeats the check for every command `agy` advertises (M15 in the
[mock tier] of [W-0rhnyj1]).

### Model errors

Antigravity reports a failed model request as text, not as an ACP error.
It retries a `429` eight times over about 135 seconds with increasing backoff,
and sends nothing over ACP meanwhile; it does not retry a `500` or a `403`.
Once it gives up, the prompt ends with `end_turn` after one agent message that
starts with `⚠ agent executor error:` and names the HTTP code and status, such
as `Error 429, … Status: RESOURCE_EXHAUSTED`.

JP fails the Turn with that message, records no response, and logs the code and
status at `warn`.
Antigravity stores the message as a step, so JP deletes the session, and the
next query forks at the end of the previous Turn ([History](#history)).
`session/cancel` ends the wait at once, so an interrupt works during the
retries.

### Context limit

Antigravity compacts a native session on its own: before any model request,
including between tool calls inside a Turn, it adds the new input to the prompt
tokens the model last reported, and at a threshold it replaces the whole history
with one summary.
It sends no ACP notice, and no setting turns it off.
A compacted session holds a history that `events.json` does not, so JP stops a
Turn before that point and fails it, as the API path does when a conversation
outgrows the context window.
Compacting stays JP's job ([RFD 064]).

JP sets `AGY_CLI_AUTO_COMPACT_OVERRIDE=100%`, which raises Antigravity's
compaction threshold to its maximum.
With that setting, a session on a 1,048,576-token window did not compact at
975,000 reported prompt tokens (93.0% of the window) and did at 985,000 (93.9%).
Setting a fixed token count near the window size does not push the threshold to
that value: with `1040000`, the session still compacted at 1,000,000 tokens.
JP's own limit is 90% of the window that `usage_update` reports as `size`, which
is at least 31,000 tokens below Antigravity's threshold on that window.
It checks that limit at three points:

- **Before the prompt.** The prompt tokens recorded for the fork-point Turn,
  plus the new prompt, carry-over, and attached resources estimated at four
  characters per token, must stay below the limit.
  Otherwise JP sends nothing.
- **When a tool call arrives.** Antigravity reports usage for a model request
  before any tool call issued by that request reaches JP's MCP server.
  When the last reported usage is at the limit, JP does not run the call and
  sends `session/cancel`.
- **Before returning a tool result.** Antigravity accumulates the size of all
  tool results received since the last usage report (ten results of about 10,000
  characters triggered compaction before the next model request).
  JP tracks the same running total.
  When the last reported usage plus the estimated size of every result returned
  since that report, including the current result, reaches the limit, JP records
  the result, does not return it, and sends `session/cancel`.

In each case the Turn fails with an error that says the conversation is close to
the model's context window and names `jp conversation compact`.
As with an interrupt, JP deletes the session, so the next query forks at the end
of the previous Turn.
The last two checks happen while Antigravity waits on JP, so no compaction
request can start in between.

When an estimate falls short and Antigravity compacts anyway, the reported usage
drops inside the Turn.
JP treats a drop as a compaction: it sends `session/cancel`, fails the Turn,
records nothing produced after the drop, and deletes the session, so the
compacted session is never forked.

### History

Every prompt runs on a native session of its own.
JP keeps a **session record** for each session, as a file in a directory it owns
inside the login directory.
A record holds the session ID and a list of **points**: the Turn boundaries at
which the session can be forked.
A point holds the ID of the Turn's last step, the prompt tokens the model
reported at that step, and a digest of the provider-visible events up to the end
of that Turn.
A forked session inherits its parent's points up to the fork point and appends a
new point when its prompt completes.
Until then, the session record stays incomplete and JP holds a lock on it for
the duration of the request.
`events.json` stores nothing about native sessions.

At query time, JP computes the digest at the end of every Turn in the `Thread`
and searches the login's completed session records for the latest Turn that has
a matching point:

- **No Turn has a point.** JP sends `session/new`, and every earlier Turn goes
  as carry-over.
  This covers a new conversation, a different machine or login, or a compaction
  that replaced the earlier Turns.
  A failed `session/fork` is handled the same way.
- **A session ends at the point.** JP sends `session/fork` for that session.
- **Every session that holds the point continues past it.** JP sends
  `session/fork` for the newest matching session, passing that point's step ID
  as the fork point.
  This follows a replay or an edit that removed later Turns, and it is the first
  query of a conversation created with `jp conversation fork --turn ..-2`.

Turns that follow the point in the `Thread` go as carry-over ahead of the
request: another provider's Turns, an edited Turn, or the retained portion of a
Turn whose trailing events were removed.
Removing events from a Turn changes the digest at its end, so that Turn has no
point, and JP forks at the end of the preceding Turn.
As a result, a removed tool call or result never reappears in the model's
history.

#### Fork

`session/fork` copies a session without opening it and adds nothing to its
history; resuming a session in a new process adds a restart notice every time.
A failed prompt leaves the session it forked from untouched.
`_meta.jetbrains.air.fork` with a step's message ID yields a fork that ends at
the close of that step's Turn.
A step keeps its ID in every fork of its session, so the fork point of a Turn is
valid in every session that holds that Turn.

#### Carry-over

Turns absent from the native session, or the retained portion of a Turn, are
prepended to the new request as a labelled transcript, preserving roles and
rendering tool calls and results as text.
They are sent once; the resulting session retains them from then on.

#### Prompt size

Antigravity truncates user message text at 192,000 bytes and appends a
`<truncated N bytes>` line without reporting the truncation to JP.
The query, text resources, and carry-over all count toward that limit.
When the combined text exceeds 192,000 bytes, JP splits it into parts of at most
192,000 bytes.
The first part is the prompt, and the `PreInvocation` hook injects the remaining
parts as user messages ahead of the first model request (see [Hooks](#hooks)).
The parts preserve their order, with the query in the final part.
JP splits on Turn and resource boundaries when possible, formatting each text
resource with its URI.
Each injected user message has the same 192,000-byte limit.
In tests, a 150,000-byte prompt with two 150,000-byte injected parts and a query
reached the model intact and in order, and both a subsequent Turn and a forked
session retained all four messages.
Antigravity treats an injected message as plain text even when it starts with a
command name.

#### Interrupt

JP sends `session/cancel` and waits for the prompt to end with `cancelled`.
Antigravity stores its own result for an interrupted tool call, while JP records
its configured cancellation response, so the two histories can differ.
JP does not record a point for the session and deletes it.
The next query forks at the end of the previous Turn and sends the committed
part of the interrupted Turn as carry-over.

#### Attachments

JP stores the resolved resources of an attachment on the request event of the
Turn that attached it.
The resources on a request travel in its prompt using the matching ACP content
block:

- text: an embedded resource;
- an image: an `image` block;
- audio: an `audio` block;
- a video or a PDF: an embedded resource that holds the bytes.

`agy` accepts all four, up to 20 MiB per attachment and 30 MiB per prompt
([Antigravity ACP documentation]).
An image and a PDF reach the model as inline data, and a fork keeps them.
Antigravity silently drops unsupported binary resources without returning an
error (neither a ZIP archive nor a text file sent as bytes reached the model).
JP validates binary resources upfront and fails the query before sending
anything if a resource has an unsupported media type or exceeds the size limits,
naming the resource in the error.
Audio and video are unmeasured ([not yet measured] in [W-0rhnyj1]).

Because resources are part of the request event, the point digest covers them,
and a forked session already holds the resources from every earlier Turn.
Attaching a URL again records its current content on the new request, and
removing an attachment leaves the recorded resources in place.
Neither changes an earlier Turn, so the query forks as usual and the fork holds
the same resources as `events.json`.
The resources of carried-over requests travel in the same blocks, in the prompt
that carries the transcript and in the order of their requests.

#### Cleanup

A native session takes at least 0.4 MB on disk and every fork is a copy, so JP
keeps as few sessions as it can:

- A session whose prompt ends without a point is deleted when its request ends.
  That covers a failed or interrupted prompt and an auxiliary request.
- When a prompt ends on a session that was forked whole, JP deletes the parent
  session, because the fork already holds every point the parent had.
  A parent that was forked at an earlier point stays, because it holds Turns the
  fork lacks and another conversation may continue from them.
- At the start of each query, JP deletes two kinds of stale sessions on the
  login: sessions with an incomplete record whose lock JP can acquire
  (indicating the creating process died), and sessions last completed or forked
  more than 30 days ago.

JP holds the lock on the session record while forking or deleting that session,
so a fork never copies a session that is being deleted.
Deleting a session loses no conversation history.
If a query's matching point is no longer available, JP forks at an earlier point
or starts a new session and sends the missing Turns as carry-over.
A fork does not depend on its parent session.
In tests, a fork answered from its full history after both of its ancestor
sessions were deleted, including one deleted while the fork was open in another
process.

JP deletes a session with Antigravity's own command, `agy conversations clean
--yes <session ID>`.
The command has no directory flag and looks in `.gemini` under the home
directory, so JP runs it with `HOME` set to the login directory.
It removes the session database and leaves `antigravity-cli/brain/<session ID>`,
which holds the session transcripts and the full text of every truncated tool
result.
JP removes that directory afterwards.

### Structured output and auxiliary requests

ACP has no schema channel, and `agy -p --json-schema` cannot select a login
directory.
For a request with a schema, the provider exposes one additional tool to
Antigravity, the **result tool**, whose input schema is the requested schema,
and the appended prompt instructs the model to answer by calling that tool once.
MCP tool arguments are always an object, so for a schema that is not an object
schema the tool's input schema is
`{"type":"object","properties":{"value":<schema>},"required":["value"]}`, and JP
unwraps `value` before validating.

The result tool belongs to the provider, not to the conversation, so a
structured response looks the same as on any other provider.
The bridge connects to an MCP endpoint that the provider serves for the request.
That endpoint lists the result tool, handles calls to it, and forwards every
other request to the MCP Host endpoint when the request has one.
The MCP Host never sees the result tool: no tool configuration can name or
disable it, it raises no approval prompt, and its call is neither shown nor
recorded as a tool call.
The provider marks the tool `antigravity/alwaysLoad`, gives it a name that
cannot collide with any MCP Host tool, and approves the ACP permission request
for it.
It validates the call arguments and emits them as the structured response, the
event every provider emits for a request with a schema.
Text the model writes outside the tool call is ignored, and a response that
never calls the result tool fails with an error.
Because a model can invoke the result tool more than once (in one of two test
runs, it sent the same arguments twice), the provider accepts the first call
whose arguments pass validation and returns a fixed acknowledgment to any
subsequent call.

Titles, Turn summaries, and inquiries reach the provider as requests with a
schema and no MCP Host endpoint, so their endpoint lists the result tool alone.
They use the same session selection as regular queries (see
[History](#history)).
An inquiry's `Thread` is the conversation up to the open Turn, so it forks at
the end of the previous Turn and sends the open Turn as carry-over.
It runs while the Turn's own `agy` process waits on a tool call, as a second
process on the same login.
A request whose `Thread` has no point runs on a new session.
None of these requests records a point on its session, and JP deletes the
session when the request finishes.

### Logins

Logins work as they do for the Anthropic ACP flow: `jp provider llm auth login
google --name <name>` registers a login directory through `ExternalAuth`, and JP
passes the Antigravity directory inside it to `agy` with `--gemini-dir`.
JP sets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` for sign-in and for every run,
which makes Antigravity keep the token in that directory rather than in the
shared OS keychain.

An unnamed `subscription` entry selects the sole registered login.
JP never falls back to the user's `~/.gemini` directory because it writes its
agent file, MCP configuration, and hooks into the Antigravity directory.

### Version pinning

The flow accepts `agy` 1.6.4 and no other version.
JP runs `agy --version` before each request and fails with both versions in the
error message when they differ.
A missing or mismatched `agy` binary never falls back to the next `auth` entry.
Antigravity's identity text is a constant checked in for that version.

Antigravity releases almost daily and updates itself in place.
JP sets `AGY_CLI_DISABLE_AUTO_UPDATE=true` on the processes it starts, which
does not stop the user's own `agy` sessions from updating the same binary.
A login therefore records the executable JP runs for it, so a pinned copy can
sit beside a self-updating one:

```sh
jp provider llm auth login google --name personal --agy /opt/agy-1.6.4/bin/agy
```

Without `--agy`, the login uses `agy` from `PATH`.
The path lives in JP's credential store with the login directory, not in
configuration: configuration is saved in conversation streams and committed with
workspace files, and [RFD 077] keeps machine-local binary paths out of it for
the same reason.
Storing the path per login also pins each login to the binary that wrote its
session state.
JP always runs the version check and supplies all CLI arguments itself.

Updating the accepted version requires a pull request that passes the checks in
[W-0rhnyj1].
Accepting a range of versions, with the identity text read from the installed
binary at run time, is deferred until those checks are automated.

## Drawbacks

- **An exact pin against daily releases.** Every accepted version requires a
  qualification run and a JP release.
  A user whose only `agy` updates itself loses the flow within days unless they
  keep a pinned copy.
- **Two histories.** The model sees Antigravity's rendering of the conversation:
  user text inside `<USER_REQUEST>` with a timestamp, tool results with a
  duration line.
  `events.json` records what JP observed, and the two can drift in ways JP does
  not detect.
- **Carry-over loses structure.** Turns absent from the native session, and the
  retained portion of an edited Turn, arrive as text, without native tool-call
  pairs.
- **Smaller tool results.** A tool result over 49,152 bytes is truncated,
  whereas the API-key path truncates at the tool's `size_threshold`, 256 KB by
  default.
  Reading a long file takes several calls on this flow.
- **Tools beyond the budget are called indirectly.** About 55,000 bytes of tool
  declarations reach the model as functions.
  The other tools are described in the system prompt and called through
  `call_mcp_tool`, which a model may use less reliably than a declared function.
- **A process per hook.** Antigravity starts the bridge command once per model
  request and once per tool call.
  It ignores a hook that fails, so JP has to detect when a truncated result was
  not restored.
- **Undocumented dependencies.** `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` appears in
  no Antigravity documentation.
  `_meta.jetbrains.air.fork`, `antigravity/alwaysLoad`, and
  `systemPrompt.append` appear only in its changelog.
  `agy conversations` has no directory flag, so JP overrides `HOME` to point it
  at the login directory.
- **Capability follows billing.** [RFD 119] holds that billing must not decide
  capability.
  Here it does: structured output and `tool_choice` are best effort, and
  sampling parameters and cache policy have no channel.
- **Token at rest.** A login keeps its OAuth token in a file, in Antigravity's
  fallback format, instead of the OS keychain.
- **Policy.** Google can change its terms, and it enforces them with automated
  checks that it does not describe.
  The consequence of a violation is suspension of Antigravity access.
  An account gets one appeal, and a second violation after a reinstatement
  suspends it permanently ([staff reply on appeals]).

## Alternatives

### A separate `antigravity` provider

It would expose the different agent-loop owner in the model ID.
The test runs closed most of the gap that argued for it: JP's prompt, JP's
tools, and JP's history operations all work.
Keeping it inside `google` preserves model IDs, `--auth`, and the `auth` chain,
as [RFD 110] did for Anthropic.

### Antigravity's default agent with hooks or strict permissions

It needs no agent file and no identity constant.
It keeps 17 built-in tools declared and about 9,000 tokens of overhead per model
request, and a blocked call costs a model round trip.

### JP's MCP server on the session

Passing it with `mcpServers` needs no bridge and no gate.
The 180-second timeout then forces the approval prompt out of the tool call and
into the permission request, which changes the MCP Host flow, and still limits
how long a tool may run.

### Antigravity's `read_file` tool for large results

With `read_file` in its tool list, the agent can read the file that holds a
truncated tool result.
A read returns 46,080 bytes and costs an extra model round trip, whereas the
`PostToolUse` hook delivers 49,152 bytes with none.
In tests, `read_file` read its own session's output file without requesting
permission, and it is unmeasured which other files in the Antigravity directory
it can access the same way.

### MCP resources for large results

JP could serve a large result as a resource for the built-in `read_resource`
tool.
Antigravity truncates MCP resources at the same 10,240-byte limit.

### Reject requests that exceed limits

JP could reject any query whose prompt exceeds 192,000 bytes of text or whose
tool declarations exceed the budget.
That would break long conversations moved to this flow and ordinary-sized tool
lists that work on the API-key path.

### Resume one native session per conversation

It leaves fewer files.
Every resume adds a restart notice to the history, and a failed prompt mutates
the only session.

### Rewrite the native state on every request

This is the [RFD 110] approach and would keep JP the conversation authority.
It is what the terms call a raw model proxy, and the state is protobuf in SQLite
with no published schema.

### Truncate a partial Turn in Antigravity's state file

Deleting rows from a fork's `steps` table keeps the retained tool calls native.
It modifies Antigravity's internal state outside any supported interface, on a
consumer account, for a case carry-over already covers.

### A version range with run-time identity capture

JP can read the identity text from the installed `agy` by pointing it at a
loopback model endpoint.
It is deferred, because an exact pin needs no production listener and the checks
are not automated yet.

### The OS keychain login for the unnamed entry

It would reuse a login the user already has.
It allows only one login per OS user, depends on the platform's keychain, and
adds a second code path.

### Headless `agy -p --json-schema` for structured output

Antigravity enforces the schema itself there.
The headless command accepts no `--gemini-dir`, so it cannot use a named login.

## Non-Goals

- Using Google's listed-applications pilot, or any direct inference on a plan.
- Editing Antigravity's session databases.
- Offering the plan's Orchestrator, Claude, or other third-party models.
- Installing or updating `agy` for the user.
- Quota cooldowns and fallback to another `auth` entry until the quota phase
  collects real exhaustion evidence.

## Risks and Open Questions

### On hold: Google suspended the author's account

While this flow was being tested, the author's account lost access to
Antigravity with the message "This service has been disabled in this account for
violation of Terms of Service".
An appeal is pending, and Google does not disclose what triggered enforcement.

Google support staff state that the interfaces this flow uses are permitted:
running the unmodified `agy` over ACP from another harness, custom agents, MCP,
hooks, and `systemPrompt.append` ([staff reply on permitted interfaces], [staff
reply on ACP]).
The same replies state that support cannot see what triggered a suspension or
lift one, and they leave open whether a host that keeps the conversation history
itself can still count as a raw model proxy.
The users who asked in those two threads had been suspended while running a
setup like this one.
Because a second violation after reinstatement is permanent ([staff reply on
appeals]), a user of this flow risks losing Antigravity access permanently.

Work on this RFD resumes when Google confirms two things: that its enforcement
no longer flags this use, and that prior suspensions for this use do not count
toward a permanent ban.

### Open questions and technical risks

- **Subscription checks have not run on 1.6.4.** The checks that send a request
  to a model on a plan login were last run on 1.5.32, and must pass on 1.6.4
  before the flow ships.
- **A real exhausted allowance is unobserved.** [Model errors](#model-errors)
  describes a `429` from the Gemini API; the plan's backend may answer
  differently.
  Unverified third-party reports say the consumer backend returned `429
  RESOURCE_EXHAUSTED` for particular system prompt wording ([oh-my-pi#19333]).
- **Identity text under a plan login is unverified.** The mock model shows it
  only for API-key sign-in, and only one model has been compared.
  With an API key, every check passed on an agent with an empty body.
  The plan's backend has not answered a request from that agent, so whether the
  text can be dropped is open.
- **Tools called through `call_mcp_tool`.** One run with one model shows that a
  Gemini model can call a tool from a description in the system prompt.
  How reliably it does so with dozens of tools, and with other models, is
  unmeasured.
- **Hooks fail open.** When a hook exceeds its timeout, Antigravity passes the
  truncated result to the model without reporting an ACP error, so JP must
  detect the missed hook and fail the Turn itself.
- **JP's real MCP server is untested behind the bridge.** The test runs used a
  stub.
- **Platforms.** Every run was on macOS.
  The token variable, process handling, and paths need Linux and Windows runs.
- **The context limit rests on estimates and a mock.** The thresholds were
  measured against a mock model on a 1,048,576-token window; whether a plan
  login or a smaller window moves them is unmeasured.
  On 1.6.4 the runs place Antigravity's threshold between 975,000 and 985,000
  tokens, at least 31,000 above JP's limit of 90% (943,718 tokens).
  If a new prompt or tool result is underestimated by more than that,
  Antigravity compacts and JP fails the Turn after the compaction request has
  already run.
- **Duplicate-login detection.** No ACP response or non-secret file in the login
  directory holds the account email that detection compares.
- **Installing an exact version.** Which install methods can hold `agy` at 1.6.4
  is unverified.
- **Overage credits.** The [Antigravity changelog] says that ACP sessions honor
  `useG1Credits` since 1.6.2, and `agy` keeps the value as written; whether the
  plan's backend honors it, and whether an account-level overage setting in the
  Antigravity App overrides it, is unverified.
- **The gate's schema files.** The gate relies on a schema cache that
  Antigravity documents for lazy loading, not on a protocol signal.
  A version that stops writing it fails every Turn at the gate's timeout, which
  qualification catches.
- **Session deletion.** `agy conversations clean` exists for a user's own
  conversations, and JP points it at a login directory by overriding `HOME`.
  It leaves `antigravity-cli/brain/<session ID>` behind, which JP removes
  separately.
- **Audio and video attachments are unmeasured.** The ACP documentation says
  that `agy` accepts them; no run has shown how they reach the model.

## Implementation Plan

No phase starts while this RFD is on hold (see [Risks and Open
Questions](#risks-and-open-questions)).

1. **Shared ACP client and mock model.** Move the Claude-independent ACP modules
   to a shared module, with no behavior change for `anthropic`.
   Add the mock Gemini endpoint to the test suite and automate the mock tier of
   [W-0rhnyj1] against an installed `agy`.
   Mergeable alone.
2. **Logins and pinning.** `ExternalAuth` for Google, `subscription` entries in
   the `auth` chain, the executable recorded with each login, the version check,
   and plan verification.
   Depends on phase 1.
   Mergeable alone: sign-in, list, and sign-out work before any query does.
3. **A Turn with tools.** A new native session with the generated agent in an
   isolated working directory, the settings file, the provider's endpoint, the
   bridge command as MCP server and as hook, the gate, tool pairing by order,
   the tool declaration budget and unmarked-tool fallback, the tool response
   ceiling, unknown-tool detection, model-error detection, the context limit,
   and one Turn with tools recorded through JP's normal stream.
   The two interface changes land here.
   Depends on phase 2.
4. **History.** Session records, fork per query, fork at a point, carry-over,
   split prompts, interrupts, attached resources, and cleanup.
   Depends on phase 3.
5. **Structured output and guards.** The result tool, auxiliary requests,
   `tool_choice`, and the command prefix.
   Depends on phase 3, independent of phase 4.
6. **Quota.** Run the error-surfacing check, capture a real quota-exhausted run,
   then classify it, record cooldowns through the credential chain of [RFD 090],
   and enable fallback.
   The same run shows whether a Turn spends purchased credits once the quota is
   exhausted.
   Depends on phase 3 and on that evidence.
7. **Platforms and documentation.** Linux and Windows qualification, setup
   documentation with an install method for the pinned version, and the
   `providers.llm.google` configuration comments.

A full qualification run for one `agy` version spends about 45,000 tokens on an
API key and about 45,000 tokens of plan allowance.

## References

- [RFD 064]: non-destructive compaction, which stays JP's own.
- [RFD 077]: why machine-local binary paths stay out of configuration.
- [RFD 090]: credential chain, named credentials and cooldowns.
- [RFD 109]: the in-process JP MCP Server and the MCP Host.
- [RFD 110]: the Anthropic ACP subscription flow this design follows.
- [RFD 115]: tool response truncation and provider ceilings.
- [RFD 119]: provider-hosted tools and the capability rule.
- [W-0rhnyj1]: Antigravity ACP qualification.
- [Antigravity ACP documentation], [Antigravity MCP documentation], [Antigravity
  custom agents], [Antigravity hooks], and [Antigravity changelog].
- [Lazy MCP tool loading], the upstream issue on the tool budget.
- [Staff reply on permitted interfaces], [staff reply on ACP], and [staff reply
  on appeals]: Google's statements on what is permitted and on suspensions.
- [MCP output limit], the upstream request for a setting on the size of tool
  results.

[Antigravity ACP documentation]: https://antigravity.google/docs/ide/extensions/acp
[Antigravity MCP documentation]: https://antigravity.google/docs/mcp
[Antigravity changelog]: https://antigravity.google/docs/changelog
[Antigravity custom agents]: https://antigravity.google/docs/subagents
[Antigravity hooks]: https://antigravity.google/docs/hooks
[Antigravity terms]: https://antigravity.google/terms
[Lazy MCP tool loading]: https://github.com/google-antigravity/antigravity-cli/issues/1530
[MCP output limit]: https://github.com/google-antigravity/antigravity-cli/issues/2547
[RFD 064]: 064-non-destructive-conversation-compaction.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 090]: 090-anthropic-subscription-auth-with-credential-fallback.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 110]: 110-anthropic-subscription-queries-via-acp.md
[RFD 115]: 115-bounded-tool-output.md
[RFD 119]: 119-provider-hosted-tools.md
[W-0rhnyj1]: ../wiki/0rhnyj1-antigravity-acp-qualification.md
[eligible coding agents]: https://aistudio.google.com/docs/google-ai-plan-in-other-apps
[mock tier]: ../wiki/0rhnyj1-antigravity-acp-qualification.md#mock-tier
[not yet measured]: ../wiki/0rhnyj1-antigravity-acp-qualification.md#not-yet-measured
[oh-my-pi#19333]: https://github.com/can1357/oh-my-pi/issues/19333
[staff reply on ACP]: https://discuss.ai.google.dev/t/antigravity-cli-disabled-for-tos-violation-while-run-through-acp-google-ai-ultra/211712/2
[staff reply on appeals]: https://discuss.ai.google.dev/t/false-service-disabled-for-violation-of-terms-of-service-error-no-account-restrictions-or-warning-emails/206699/2
[staff reply on permitted interfaces]: https://discuss.ai.google.dev/t/antigravity-access-suspended-while-using-agy-acp-with-a-custom-agent-and-systemprompt-append-from-opencode-which-part-is-not-allowed/210892/2
