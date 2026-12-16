# Antigravity ACP qualification

- **Status**: Reference
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-16
- **Parent**: W-00pe50b
- **Label**: domain=llm
- **Label**: relevant-rfd=151
- **Summary**: What a change to the accepted `agy` version must show before it
  merges: the checks per tier, their results on 1.5.32, and what is still
  unmeasured.

JP does not ship the Google subscription flow yet; RFD 151 describes its design.
This page lists the acceptance checks for that flow and the results measured on
`agy` 1.5.32 in December 2026.
The initial implementation and every subsequent version bump must pass this
list.

The flow runs the Antigravity CLI (`agy acp`) as an ACP agent and accepts
exactly one `agy` version.
Antigravity ships a release every day or two.
Between 1.5.11 and 1.5.32 it changed how MCP tools are loaded, added
`session/fork`, and began honoring permission rules in ACP sessions.
A version change is therefore a qualification run, not a constant edit.

## What a version change contains

A pull request that changes the accepted version includes:

- the version constant, and the identity text constant when check M3 shows the
  text changed;
- ACP fixtures re-recorded against the candidate version;
- a report with the output of `agy --version`, the result of every check below,
  and the tool budget measured in M8;
- an edit to the "Expected" columns on this page wherever the candidate behaves
  differently and the flow was adapted to it.

A check without an automated test is run by hand, and its result goes in the
report.
Omit account emails and token files from the pull request.

## Tiers

The checks fall into three tiers by what they require.

| Tier         | Needs                                                  | Spends                                        |
| ------------ | ------------------------------------------------------ | --------------------------------------------- |
| Mock model   | The candidate `agy` and a local mock Gemini API server | Nothing                                       |
| API key      | `GEMINI_API_KEY`                                       | Tens of thousands of tokens on a Flash model  |
| Subscription | A Google AI plan login                                 | Tens of thousands of tokens of plan allowance |

Run them in that order and stop at the first failure.
Set `AGY_CLI_DISABLE_AUTO_UPDATE=true` for every `agy` process, so the candidate
does not replace itself during the run.

The mock tier points `agy` at a local mock Gemini API server:

- a scratch Antigravity directory, passed with `--gemini-dir`, whose
  `antigravity-cli/settings.json` holds `{"modelProvider": "gemini"}`;
- a dummy `GEMINI_API_KEY`, and `GOOGLE_GEMINI_BASE_URL` set to the mock
  server's address;
- `authenticate` with the `gemini-api-key` method.

The mock server records the system instruction, the declared tools, and the
contents of every request, and answers with scripted text or function calls.
It is the only tier that shows what `agy` sends to a model, and it involves no
real key or account.

## Mock tier

| #   | Check               | Expected on 1.5.32                                                                                                                                                                                                                                                                                                                                                                                                     |
| --- | ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| M1  | Command surface     | `agy --version` prints the candidate version. `agy acp --help` lists `--gemini-dir`, `--agent`, `--log-file`, and `--login`.                                                                                                                                                                                                                                                                                           |
| M2  | Capabilities        | `initialize` returns protocol version 1 with `sessionCapabilities.fork`, and `_meta.antigravity` holds `systemPrompt.append`, `tier`, and `turnUsage`.                                                                                                                                                                                                                                                                 |
| M3  | Identity text       | The default agent's system instruction contains one `<identity>` block. It equals the checked-in constant for every model the flow offers.                                                                                                                                                                                                                                                                             |
| M4  | Generated agent     | With the flow's agent file, the system instruction is the identity block followed by the appended system prompt, and nothing else.                                                                                                                                                                                                                                                                                     |
| M5  | Declared tools      | The request declares JP's tools plus `list_resources`, `read_resource`, and `manage_task`. `call_mcp_tool` is not declared.                                                                                                                                                                                                                                                                                            |
| M6  | Residual built-ins  | Against a server that offers only tools, `list_resources` and `read_resource` report no resources and `manage_task` reports no tasks. None requests permission.                                                                                                                                                                                                                                                        |
| M7  | Tool loading        | A tool marked `antigravity/alwaysLoad`, served by a stdio server in `config/mcp_config.json`, is declared by name on the first prompt when the prompt is sent after the bridge has written that server's `tools/list` reply to `agy`. If the prompt is sent earlier, the first prompt lacks the tool. Repeat with the bridge delaying its forwarding of the reply, and with no pause between the reply and the prompt. |
| M8  | Tool budget         | Run with JP's real tool list and with a token-dense synthetic catalog of large enum schemas. Record, for each, the cutoff in bytes and in estimated tokens, and whether `agy` drops tools by list order or by size. On 1.5.32, 61 marked tools of about 120 KB declared 39; the rest were absent, and calling one failed as an unknown tool.                                                                           |
| M9  | Long call           | A 200-second call on a config-file server with `timeoutSeconds: -1` completes, and `agy` prefixes its result with a `Duration:` line. On a server passed with `session/new` the same call is aborted at 180 seconds.                                                                                                                                                                                                   |
| M10 | Call order          | Each JP tool call is preceded by `session/request_permission` naming `mcp_jp_<tool>` and the call's ID. Multiple calls issued in one model step execute sequentially: permission request, MCP call, completion. The MCP request carries no tool call ID, and the `toolSummary` argument appears on the ACP side only.                                                                                                  |
| M11 | Fork                | `session/fork` copies a session without opening it first, three forks deep, and adds no message to the history. `session/resume` and `session/load` in a new process each add a restart notice; the flow uses neither.                                                                                                                                                                                                 |
| M12 | Fork point          | `_meta.jetbrains.air.fork` with `{"version": 1, "messageId": "step-N"}` yields a fork that ends at the close of the Turn containing step N. An unknown step fails with `-32602`.                                                                                                                                                                                                                                       |
| M13 | Attachments         | Between two queries, adding an attachment puts it in the next model request once. Removing or replacing an attachment omits the old resource from the next request.                                                                                                                                                                                                                                                    |
| M14 | Cancel              | `session/cancel` during a tool call ends the prompt with `stopReason: "cancelled"`. A fork of that session accepts a new prompt.                                                                                                                                                                                                                                                                                       |
| M15 | Slash commands      | Under the flow's agent, `agy` advertises `plan`, `learn`, and `usage`. A bare `/usage` is answered with no model request, and `/compact` reaches the model as text.                                                                                                                                                                                                                                                    |
| M16 | File token storage  | With `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, `session/new` in a directory without a token file fails with `-32000 Authentication required`, even when the OS keychain holds a login.                                                                                                                                                                                                                                     |
| M17 | Error surfacing     | The mock server returns `429 RESOURCE_EXHAUSTED`, once on the first request of a Turn and once after a tool call. Record the stop reason, updates, error, and usage that ACP reports for each.                                                                                                                                                                                                                         |
| M18 | Workspace isolation | In a workspace whose `.agents/` holds a hook, a stdio MCP server, a plugin, an agent, and a rule, each of which writes a marker file when loaded, a Turn under the flow's setup writes no marker file and declares no tool from that MCP server.                                                                                                                                                                       |

M6 and the three-call case of M10 were measured on 1.5.11 and not repeated on
1.5.32.
M3 was measured for one model.
M13, M17, and M18, M7's delayed and no-pause runs, and M8 with JP's real and
token-dense catalogs have not been run on any version.

## API key tier

Use one Flash model at low thinking, under the flow's agent, with every query in
a new `agy` process.

| #   | Check           | Expected on 1.5.32                                                                                                                                                                        |
| --- | --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| K1  | Tool and prompt | The model calls a JP tool declared through M7 and follows an instruction given only in the appended system prompt.                                                                        |
| K2  | History         | A fork in a new process answers from earlier Turns, including a tool result.                                                                                                              |
| K3  | Carry-over      | Both a new session and a fork at a Turn boundary answer from earlier Turns carried over as text in the first prompt, including the retained portion of a Turn that ends on a tool result. |
| K4  | Result tool     | Given a tool whose input schema is the requested schema and an appended instruction to answer through it, the model calls it once with valid arguments.                                   |
| K5  | Usage           | The prompt reply reports `inputTokens`, `outputTokens`, `cachedReadTokens`, and `thoughtTokens`, summed over the Turn's model requests. `inputTokens` excludes cached reads.              |
| K6  | Cache           | Of three queries, each a fork in a new process with a prompt of about 12,000 tokens, the second and third read about 80% of their input from the cache.                                   |

## Subscription tier

Use the cheapest model the plan offers, at low thinking.

| #   | Check              | Expected on 1.5.32                                                                                                                                                                                                                                                                         |
| --- | ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| S1  | Sign-in            | `agy acp --login --gemini-dir <dir>` with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` writes `antigravity-cli/antigravity-oauth-token` into the directory and raises no keychain prompt on macOS.                                                                                                 |
| S2  | Plan               | `session/new` without `authenticate` returns `_meta.antigravity.tier` with the plan's name and ID (`Google AI Pro`, `g1-pro-tier`). Under an API key the field is absent.                                                                                                                  |
| S3  | Catalog            | Record the model options, thinking levels and modes the login offers. Google AI Pro offers `gemini-4-neon`, `gemini-4-carbon`, `gemini-4-hydrogen`, three Orchestrator options and two Claude models, levels `low` to `xhigh`, and the modes `default`, `accept-edits`, `auto` and `plan`. |
| S4  | Backend acceptance | K1 to K4 and K6 pass on the plan's backend with the flow's agent and an appended system prompt of about 9,000 tokens. K6 reads about 75% of its input from the cache.                                                                                                                      |
| S5  | Quota readout      | A bare `/usage` reports the weekly and five-hour allowance left, with reset times, and makes no model request.                                                                                                                                                                             |
| S6  | Two logins         | Two directories signed in under S1 each open a session on their own login, and a directory that uses the OS keychain is unaffected.                                                                                                                                                        |
| S7  | Overage setting    | After a run, the login directory's `antigravity-cli/settings.json` holds `useG1Credits: false`, and `agy` does not overwrite it. Whether a Turn spends purchased credits once the quota is exhausted is recorded under Quota evidence.                                                     |

S6 has been run with the same Google account in every directory.
K3 and S7 have not been run.

## Not yet measured

- Linux and Windows: every run so far was on macOS.
- A token refresh under file token storage, alone and with two queries running.
- The identity text under a subscription login, which the mock tier cannot see.
- JP's real MCP server behind the M7 stdio bridge: the runs used a stub.

## Quota evidence

No run has hit a plan limit yet, so ACP's behavior on quota exhaustion is not
yet documented here.
Until then, the flow must log a `warn` event whenever Antigravity or the model
returns an error that could indicate quota exhaustion.
A run with `JP_DEBUG` set keeps its trace log, which then holds those events.
When a run reaches a limit, add an entry with:

- the `agy` version and the plan;
- where in the Turn it happened: on the first model request, or after tool
  calls;
- what ACP reported: the stop reason, any update or error, and the usage;
- the `/usage` readout taken right after;
- whether the Turn spent purchased AI credits.

Two unverified third-party reports note that Antigravity may deliver a failed
Turn as warning text followed by `end_turn`, and that the consumer backend has
returned `429 RESOURCE_EXHAUSTED` for particular system prompt wording.
