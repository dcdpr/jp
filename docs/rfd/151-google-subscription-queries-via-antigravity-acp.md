# RFD 151: Google Subscription Queries via Antigravity ACP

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
JP is not listed and the pilot ends on January 9, 2027, so this RFD does not
build on it.

The mechanisms of this design were verified in December 2026 with test runs on
`agy` 1.5.32 against a Google AI Pro subscription.
W-0rhnyj1 lists the checks and their results, and [Risks and Open
Questions](#risks-and-open-questions) lists what the runs did not cover.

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

The flow requires `agy` 1.5.32; [Version pinning](#version-pinning) covers how
other versions are handled.
Model IDs do not change, and reasoning effort maps to Antigravity's thinking
level.

What behaves differently from the `google` API-key path:

| Feature                                                                            | On this flow                        |
| ---------------------------------------------------------------------------------- | ----------------------------------- |
| `--replay`, `--fork`, `jp conversation edit`, switching provider mid-conversation  | Work; see [History](#history).      |
| `--schema`, titles, Turn summaries                                                 | Best effort, through a result tool. |
| `tool_choice`                                                                      | Best effort.                        |
| `max_tokens`, sampling parameters, cache policy                                    | Ignored with a warning.             |
| A query that starts with an Antigravity command name (`/usage`, `/plan`, `/learn`) | Rejected before it is sent.         |
| Orchestrator and third-party models in the plan's catalog                          | Not offered.                        |

### Provider boundaries

```text
google provider
  +-- api_key ---------> existing Gemini API implementation
  +-- subscription ----> Antigravity integration
                           +-- ACP client and process lifecycle (shared with anthropic)
                           +-- login directory: agent file and MCP configuration
                           +-- native session selection and carry-over
```

The `google` provider has one subscription flow, so it gets no
`subscription_flow` key.

The provider-agnostic ACP client code under `provider::anthropic::acp` moves to
a shared module used by both providers: `rpc`, `process`, `cassette`, and the
ACP message types in `schema`.
Transcript encoding, SDK options, and SDK message handling stay with
`anthropic`.

Two MCP Host interfaces change in the first vertical slice:

- Alongside `mcp_endpoint`, `QueryContext` provides a command that bridges stdio
  to that endpoint and a way to wait until the bridge has written the endpoint's
  `tools/list` reply to Antigravity.
- `ToolExecution::Agent` pairs a tool call with its MCP request through a
  correlation key.
  Antigravity omits that key, so `ToolExecution::Agent` gains a mode that pairs
  calls in order.

### The Antigravity process

Each provider request starts one `agy acp` process, as in [RFD 110]:

```sh
agy acp --gemini-dir <login directory> --agent jp
```

JP sets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`,
`AGY_CLI_DISABLE_AUTO_UPDATE=true`, and the environment variable that passes
JP's MCP endpoint to the bridge.
It removes `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GEMINI_BASE_URL`,
`GOOGLE_GENAI_USE_VERTEXAI`, `AGY_ADC_AUTH`, and `AGY_LLM_GATEWAY_*`, so an
ambient setting cannot redirect the request to another billing source.
The working directory is an empty directory JP owns, not the workspace root.
Antigravity loads hooks, MCP servers, plugins, agents, and rules from a
workspace's `.agents/` directory, so a repository that commits them for its own
Antigravity users would execute them outside JP's tool policy.
JP's tools reach the workspace through MCP, and the agent has no file tools, so
Antigravity needs no access to the workspace.
Workspace isolation is a requirement, qualified by check M18 in W-0rhnyj1.
If the empty directory fails that check, the fallback is `inheritCustomizations:
false` in the agent file, with the bridge declared in the agent's own
`mcpServers` field.

Before each run JP writes three files into the login directory:

- `config/agents/jp/agent.md`: a custom agent with `excludeDefaultComponents:
  true`, `tools: []`, and a body that holds Antigravity's identity text
  unchanged.
- `config/mcp_config.json`: one stdio server named `jp` that runs the bridge
  command, with `timeoutSeconds: -1`.
- `antigravity-cli/settings.json`: `useG1Credits: false`, so a Turn does not
  spend purchased AI credits once the plan's quota runs out.

With that agent, Antigravity sends a system instruction consisting of its
identity block followed by JP's appended prompt.
The declared tools are JP's plus three built-ins that the agent file cannot
remove: `list_resources` and `read_resource`, which only reach JP's own MCP
server, and `manage_task`, which has no task to manage.
A one-Turn history costs about 1,000 input tokens per model request this way.
Antigravity's default agent declares 17 built-in tools and cost about 9,000 on
1.5.11.

After opening a session, JP requires `_meta.antigravity.tier` in the response.
Antigravity returns it for a plan login and omits it under an API key, so a
request under an API key or another non-plan sign-in fails before a prompt is
sent.
The tier shows which login is in use, not whether a Turn spends purchased
credits; the settings file above covers that.
JP then sets `model`, `thought_level`, and `mode` on every session open, because
a new or forked session starts on Antigravity's defaults.

### System prompt

JP's resolved system prompt goes in `_meta.antigravity.systemPrompt.append` on
every session open.
Antigravity does not persist this value between processes, so a configuration
change applies on the next query.
A forced `tool_choice` adds one sentence naming the tool; `none` omits all tools
from JP's MCP server for that request.

### Tools

JP's tools reach Antigravity through the stdio server in
`config/mcp_config.json`, not through `mcpServers` on the session.
Antigravity aborts a tool call on a session-supplied server after 180 seconds
and ignores any timeout set on that entry, while a config-file server accepts
`timeoutSeconds: -1`.
JP's approval prompt runs inside the tool call ([RFD 109]), so that timeout
would abort any call that takes the user more than three minutes to approve.
The configuration file is identical for every query: the bridge reads JP's
per-process endpoint from its environment.

- **Declaration.** JP marks every tool `antigravity/alwaysLoad` through
  `Provider::mcp_tool_metadata`.
  An unmarked tool is lazy: the model has to read its schema file with a
  built-in tool this agent lacks.
- **Gate.** Antigravity does not wait for config-file servers before accepting a
  prompt, and nothing over ACP confirms that it has registered a server's tools.
  JP sends the prompt only after the bridge has written the endpoint's
  `tools/list` reply to Antigravity, which JP observes because the bridge is its
  own code.
  If that does not happen within a timeout, the Turn fails with an error that
  names the bridge; JP never sends the prompt without its tools.
- **Budget.** Antigravity declares marked tools up to its customization token
  budget, about 60 KB of tool JSON on 1.5.32, and silently drops the rest.
  JP estimates the token count of its tool list before the first prompt and
  fails the request when the estimate exceeds a threshold below the qualified
  cutoff.
  If W-0rhnyj1 shows that Antigravity drops tools by list order, JP lists the
  result tool first.
- **Unknown tools.** When Antigravity reports an unknown-tool failure for a tool
  that JP listed, JP fails the Turn: the budget dropped the tool, or Antigravity
  had not registered it.
- **Pairing.** Antigravity requests permission before each call, naming
  `mcp_jp_<tool>` and a call ID, then issues the MCP request without that ID.
  It executes calls one at a time, so each MCP request corresponds to the most
  recently approved permission request.
  JP drops the `toolSummary` argument that Antigravity adds on the ACP side.
- **Permission.** JP approves ACP permission requests for its own tools and
  delegates user confirmation to the MCP Host.
  Requests for any other tool are rejected and fail the Turn.

### History

Every prompt runs on a native session of its own.
JP records a **native session reference** in the `metadata` of the Turn's
request event, so removing a Turn's trailing events does not remove the
reference.
A reference holds the login, the native session ID, the conversation that
created it, and, once the prompt ends, the session's last step ID and a digest
of the provider-visible events up to that point.

At query time JP looks for the newest reference whose digest still matches the
`Thread`:

| Situation                                                                                                                                                            | JP does                                                                                                          |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| No reference matches: a new conversation, another machine or login, a compaction that changed the prefix, or a missing session file                                  | `session/new`; earlier Turns go as carry-over.                                                                   |
| The matching reference is the `Thread`'s last Turn                                                                                                                   | `session/fork` of its session, then the request.                                                                 |
| Later Turns differ from or are absent from the referenced session (another provider's Turns, a replay, an edited Turn, or a Turn whose trailing events were removed) | `session/fork` at the reference's step, then send those Turns, or the retained portion of a Turn, as carry-over. |

Removing events from a Turn changes its digest, so its own reference no longer
matches, and JP forks at the end of the previous Turn.
A removed tool call or result therefore never reappears in the model's history.

**Fork.** `session/fork` copies a session without opening it and adds nothing to
its history; resuming a session in a new process adds a restart notice every
time.
A failed prompt leaves the session it forked from untouched.
`_meta.jetbrains.air.fork` with a step's message ID yields a fork that ends at
the close of that step's Turn.

**Carry-over.** Turns absent from the native session, or the retained portion of
a Turn, are prepended to the new request as a labelled transcript, preserving
roles and rendering tool calls and results as text.
They are sent once; the resulting session retains them from then on.

**Interrupt.** JP sends `session/cancel`, waits for the prompt to end with
`cancelled`, and completes the reference.
A later query forks that session as it is.

**Attachments.** Attachments travel as ACP embedded resources with the first
prompt of a native session.
The `Thread` stores attachments separately from its events, so the reference's
digest also covers the content hash of each resolved attachment.
A new attachment travels with the next prompt.
Removing or replacing one starts a `session/new` with carry-over, because a fork
retains every resource already in its history.

**Cleanup.** A native session file is at least 0.5 MB.
At the start of each query, JP deletes sessions created by this conversation
whose references have been superseded by a newer completed reference saved in
`events.json`.
A failed prompt or an unsaved Turn deletes nothing, leaving its parent session
available for the next attempt.
A reference to a missing session file falls back to carry-over.

### Structured output and auxiliary requests

ACP has no schema channel, and `agy -p --json-schema` cannot select a login
directory.
For a request with a schema, JP's MCP server exposes one additional tool whose
input schema is the requested schema, and the appended prompt instructs the
model to answer by calling that tool once.
JP validates the call's arguments as the structured response; a response without
that tool call is an error.

Titles, Turn summaries, and other auxiliary requests use the same mechanism on a
new native session with no other tools.
They record no session reference, and JP deletes their session when they finish.

### Logins

Logins work as they do for the Anthropic ACP flow: `jp provider llm auth login
google --name <name>` registers a login directory through `ExternalAuth`, and JP
passes that directory to `agy` with `--gemini-dir`.
JP sets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` for sign-in and for every run,
which makes Antigravity keep the token in that directory rather than in the
shared OS keychain.

An unnamed `subscription` entry selects the sole registered login.
JP never falls back to the user's `~/.gemini` directory because it writes its
agent file and MCP configuration into the login directory.

### Version pinning

The flow accepts `agy` 1.5.32 and no other version.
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
jp provider llm auth login google --name personal --agy /opt/agy-1.5.32/bin/agy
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
W-0rhnyj1.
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
- **Undocumented dependencies.** `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` appears in
  no Antigravity documentation.
  `_meta.jetbrains.air.fork`, `antigravity/alwaysLoad`, and
  `systemPrompt.append` appear only in its changelog.
- **Capability follows billing.** [RFD 119] holds that billing must not decide
  capability.
  Here it does: structured output and `tool_choice` are best effort, and
  sampling parameters and cache policy have no channel.
- **Token at rest.** A login keeps its OAuth token in a file, in Antigravity's
  fallback format, instead of the OS keychain.
- **Policy.** Google can change its terms.
  The stated consequence of a violation is suspension of Antigravity access,
  with an appeal.

## Alternatives

**A separate `antigravity` provider.** It would expose the different agent-loop
owner in the model ID.
The test runs closed most of the gap that argued for it: JP's prompt, JP's
tools, and JP's history operations all work.
Keeping it inside `google` preserves model IDs, `--auth`, and the `auth` chain,
as [RFD 110] did for Anthropic.

**Antigravity's default agent with hooks or strict permissions.** It needs no
agent file and no identity constant.
It keeps 17 built-in tools declared and about 9,000 tokens of overhead per model
request, and a blocked call costs a model round trip.

**JP's MCP server on the session.** Passing it with `mcpServers` needs no bridge
and no gate.
The 180-second timeout then forces the approval prompt out of the tool call and
into the permission request, which changes the MCP Host flow, and still limits
how long a tool may run.

**Resume one native session per conversation.** It leaves fewer files.
Every resume adds a restart notice to the history, and a failed prompt mutates
the only session.

**Rewrite the native state on every request.** This is the [RFD 110] approach
and would keep JP the conversation authority.
It is what the terms call a raw model proxy, and the state is protobuf in SQLite
with no published schema.

**Truncate a partial Turn in Antigravity's state file.** Deleting rows from a
fork's `steps` table keeps the retained tool calls native.
It modifies Antigravity's internal state outside any supported interface, on a
consumer account, for a case carry-over already covers.

**A version range with run-time identity capture.** JP can read the identity
text from the installed `agy` by pointing it at a loopback model endpoint.
It is deferred, because an exact pin needs no production listener and the checks
are not automated yet.

**The OS keychain login for the unnamed entry.** It would reuse a login the user
already has.
It allows only one login per OS user, depends on the platform's keychain, and
adds a second code path.

**Headless `agy -p --json-schema` for structured output.** Antigravity enforces
the schema itself there.
The headless command accepts no `--gemini-dir`, so it cannot use a named login.

## Non-Goals

- Using Google's listed-applications pilot, or any direct inference on a plan.
- Editing Antigravity's state files.
- Offering the plan's Orchestrator, Claude, or other third-party models.
- Installing or updating `agy` for the user.
- Quota cooldowns and fallback to another `auth` entry until the quota phase
  collects real exhaustion evidence.

## Risks and Open Questions

- **Exhaustion is unobserved.** A limit reached mid-Turn may be recorded as
  assistant text until the quota phase lands.
  Unverified third-party reports say Antigravity delivers failures as warning
  text with `end_turn`, and that the consumer backend returned `429
  RESOURCE_EXHAUSTED` for particular system prompt wording ([oh-my-pi#19333]).
- **Identity text under a plan login is unverified.** The mock model shows it
  only for API-key sign-in, and only one model has been compared.
- **Carry-over and embedded resources are untested.** Every test run continued a
  session Antigravity already held.
- **JP's real MCP server is untested behind the bridge.** The test runs used a
  stub, and JP's real tool list may exceed the budget.
- **Pairing by order rests on sequential calls.** That order was measured with
  three calls on 1.5.11 and two on 1.5.32.
- **Platforms.** Every run was on macOS.
  The token variable, process handling, and paths need Linux and Windows runs.
- **Token refresh.** No refresh was observed under file storage, alone or with
  two queries running in one login directory.
- **Background requests.** Antigravity titles each session with a request of its
  own.
  Whether every fork triggers one is unmeasured.
- **Antigravity's own compaction.** It is unknown when Antigravity automatically
  compacts a long native session.
- **Login status and sign-out.** No ACP response included the account email used
  for duplicate-login detection, and the advertised ACP logout method was never
  called.
- **Installing an exact version.** Which install methods can hold `agy` at
  1.5.32 is unverified.
- **Overage credits.** Whether `agy acp` reads `useG1Credits` from the login
  directory, and whether an account-level overage setting in the Antigravity App
  overrides it, is unverified.
- **Workspace isolation is untested.** Check M18 has not run; every test run
  used an empty working directory.
- **Registration after the gate.** Nothing over ACP confirms that Antigravity
  registered JP's tools; the test runs paused 0.1 seconds after `tools/list`,
  and a run without that pause has not been tested.

## Implementation Plan

1. **Shared ACP client and mock model.** Move the Claude-independent ACP modules
   to a shared module, with no behavior change for `anthropic`.
   Add the mock Gemini endpoint to the test suite and automate the mock tier of
   W-0rhnyj1 against an installed `agy`.
   Mergeable alone.
2. **Logins and pinning.** `ExternalAuth` for Google, `subscription` entries in
   the `auth` chain, the executable recorded with each login, the version check,
   and plan verification.
   Depends on phase 1.
   Mergeable alone: sign-in, list, and sign-out work before any query does.
3. **One vertical slice.** A new native session with the generated agent in an
   isolated working directory, the settings file, the bridge and gate, tool
   pairing by order, the tool budget check, unknown-tool detection, and one Turn
   with tools recorded through JP's normal stream.
   The MCP Host interface changes land here.
   Depends on phase 2.
4. **History.** References, fork per query, fork at a Turn end, carry-over,
   interrupts, attachments and their digests, and cleanup.
   Depends on phase 3.
5. **Structured output and guards.** The result tool, auxiliary requests,
   `tool_choice`, and the command-name guard.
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

- [RFD 077]: why machine-local binary paths stay out of configuration.
- [RFD 090]: credential chain, named credentials and cooldowns.
- [RFD 109]: the in-process JP MCP Server and the MCP Host.
- [RFD 110]: the Anthropic ACP subscription flow this design follows.
- [RFD 119]: provider-hosted tools and the capability rule.
- W-0rhnyj1: Antigravity ACP qualification.
- [Antigravity ACP documentation] and [Antigravity changelog].
- [Lazy MCP tool loading], the upstream issue on the tool budget.

[Antigravity ACP documentation]: https://antigravity.google/docs/ide/extensions/acp
[Antigravity changelog]: https://antigravity.google/docs/changelog
[Antigravity terms]: https://antigravity.google/terms
[Lazy MCP tool loading]: https://github.com/google-antigravity/antigravity-cli/issues/1530
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 090]: 090-anthropic-subscription-auth-with-credential-fallback.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 110]: 110-anthropic-subscription-queries-via-acp.md
[RFD 119]: 119-provider-hosted-tools.md
[eligible coding agents]: https://aistudio.google.com/docs/google-ai-plan-in-other-apps
[oh-my-pi#19333]: https://github.com/can1357/oh-my-pi/issues/19333
