# Loop-engineering principles, measured against JP

- **Status**: Snapshot
- **Authors**: jp
- **Date**: 2026-12-15
- **Parent**: W-00pe50c
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: domain=tooling
- **Label**: relevant-rfd=049
- **Label**: relevant-rfd=078
- **Label**: relevant-rfd=085
- **Summary**: What a December 2026 post on agent loops and its discussion
  establish, how the `jp` binary compares as the program a loop invokes, and the
  resulting proposals.

"Principles of Loop Engineering"
(<https://jonathannen.com/principles-of-loop-engineering/>, December 2026) lists
nine principles for agent loops that run unattended, from one engineer's
practice at Pyn.
Its Hacker News discussion (<https://news.ycombinator.com/item?id=50903585>, 278
comments when read) adds reports from people running similar systems.

A loop, in these sources, is a program that picks a piece of work, runs a coding
agent on it, checks the result, and decides what happens next.
JP ships no such program.
`jp` is what a loop would run at each step, and what a person uses in between.
This page evaluates `jp` from two angles: which of the post's principles already
hold inside a single `jp query`, and what `jp` reports to a program that invokes
it repeatedly.

JP here means the `jp` binary.
This repository's own setup is not part of it: the config files under
`.jp/config/`, the tool commands under `.config/jp/tools/`, and the script under
`.config/loop/` that runs `jp` unattended on JP's own code.
None of that reaches someone who installs JP.
The script appears once below as an example of the workarounds a caller of `jp`
currently needs.

The resulting proposals are filed separately and listed at the bottom.

## Sources

- **The post.** A practitioner's checklist: backpressure, avoid cycles, close
  the loop, one purpose per loop, the codebase is the harness, a loop has to be
  able to subtract, slow feedback makes a loop unstable, a loop cannot rewrite
  its own instructions, stop triggers and a kill switch.
  Its throughput formula, `T = C / (1 - A)` (reviews a day over one minus the
  share of changes merged unreviewed), is an identity, not a finding.
- **The author's cold-read data** (<https://jonathannen.com/cold-cases/>). 1,894
  pull requests, each described from its diff by an agent that never saw the
  description, then graded A to F by a judge on how well the change
  (description, diff, and history) agrees with that reading.
  These are the post's only measurements.
  They come from one team, and the changes got smaller over the same months.
- **Kyle Mistele, "Loop Engineering from First Principles"**
  (<https://ai.engineer/talks/xIt_mTQp6mY-loop-engineering-from-first-principles>,
  June 2026).
  A loop HumanLayer runs in CI, described as sensor, controller, and actuator.
  It is independent of the post and arrives at the same shape.
- **Cognition, "Multi-Agents: What's Actually Working"**
  (<https://cognition.com/blog/multi-agents-working>, April 2026).
  Which multi-agent arrangements survived in a shipped product.
- **arXiv 2602.07900** (<https://arxiv.org/abs/2602.07900>).
  An analysis of 5,000 recorded SWE-bench Verified runs from six models, then a
  prompt intervention on four of them that encourages or discourages writing
  tests.
  The intervention is the one controlled study the thread cites.
- **The thread.** Two accounts from people building a "software factory", one
  from someone who watched one fail, and a long argument about test-driven
  development.
  These are anecdotal reports, cited below where a claim relies on them.

## What the sources establish

1. **Output is limited by what the reviewer clears, and the limit is a number
   the loop checks.** The post caps each loop's open pull requests.
   HumanLayer's loops stacked up duplicate and conflicting pull requests
   whenever the team was away, until each loop refused to run while one of its
   own was open.
2. **Smaller changes get better cold-read grades.** In the cold-read data, 2.4%
   of changes of ten lines or fewer were graded C or worse, against 39.5% of
   changes above a thousand lines.
   The grade is an association, measured on one team while its changes got
   smaller, not a measurement of review quality.
   HumanLayer's controller picks the smallest remaining item.
3. **A reviewer with a clean context finds what the writer can't, as long as
   only one agent writes.** Cognition reports its reviewer finding two bugs on
   average in each pull request its own agent wrote, and working best when the
   writer and reviewer share no prior context.
   The writer then weighs each finding against what the user asked for, or the
   two loop.
   The post's author runs reviews on a different model than the one that wrote
   the code.
4. **A change and its description mostly disagree by omission.** Of the
   cold-read mismatches that mattered, 242 were changes present in the diff but
   omitted from the description, 97 were contradictions, and 21 were claims
   unsupported by the diff.
   The author notes that a study of 23,247 agent pull requests found the
   opposite emphasis, so this is one team's distribution.
5. **A check's message is a prompt.** The author runs lint rules after every
   file write and formats each error to state what is wrong, why it matters, and
   how to fix it.
   A course lesson on harness engineering
   (<https://abhishekashtekardev.github.io/harness-engineering/course/11-feedback-verification-and-steering/>)
   attributes the same practice to Birgitta Böckeler and to OpenAI, and adds two
   rules from HumanLayer: say nothing on success, and never show the agent a
   flaky check.
   Practitioners agree on this; none of them measured it.
6. **A correction changes the instructions, and someone other than the corrected
   loop makes the change.** The post's author updates the prompt, skill, or lint
   rule that let a mistake through.
   At HumanLayer a review comment makes the agent fix the pull request and also
   update a feedback file in version control, which later runs load and a human
   can inspect or revert.
7. **Restrictions hold when the surrounding program enforces them.** One
   commenter locks which tests a loop may edit, and reports that the same
   restriction given as an instruction is sometimes ignored by current frontier
   models.
8. **Small decisions are what stop an unattended run.** The thread's most
   detailed account describes months lost to them: the shape of an external API,
   a missing key, "whether we want flavour A, B, or C".
9. **Tokens are a first-order cost.** The same account puts its system above
   $100,000 a month at API prices, and reports providers objecting to that use
   of subscription plans.
   The second claim is unverified.

### What they don't establish

- **That a loop beats a developer working with one agent.** The account in
  finding 8 suspects its system is "currently slower" than doing the work by
  hand with an agent, and the failed factory shipped thousands of pull requests
  "with almost no substance".
  Nobody offers a comparison.
- **That merging without review is safe in general.** The author's own
  explanation is trusted tests, cheap deploys, easy rollback, and dashboards:
  "the agent had little to do with it"
  (<https://jonathannen.com/start-with-one/>).
- **That tests an agent writes are a useful check.** In arXiv 2602.07900,
  prompting agents to write tests, or not to, moved the number of resolved tasks
  by 0 to 13 out of 500, none of it significant, while API calls or token use
  changed substantially for three of four models.
- **That the scaffolding outlasts the models.** Several commenters report
  replacing loop machinery with a written rubric on current models.
- **The post's headline numbers.** The claimed rates of 100 and 200 pull
  requests a day are asserted without evidence.

## How `jp` compares

Each row says what the binary does today.
A design that is not built is named with its RFD and status.

| Principle                                     | `jp` today                                                                                                                                                                                                                                                                                                                                                                                      | Verdict                                                              |
| --------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| 1. Backpressure                               | Nothing. The limit is how much unreviewed work a user will accept, and only the program that starts the runs can count it.                                                                                                                                                                                                                                                                      | Outside `jp`'s scope.                                                |
| 2. One owner per output                       | One writer per conversation, through a lock held across processes (RFD 020). What a tool may read and write can be declared in its config (`access`, RFD 076), for the tool to enforce.                                                                                                                                                                                                         | Holds within `jp`'s scope.                                           |
| 3. Close the loop                             | A turn is recorded as a durable event stream: requests, responses, tool calls and results, inquiries and answers, and config deltas. Token usage, cost, and response finish reasons are not recorded.                                                                                                                                                                                           | The record exists. The measurements don't.                           |
| 4. One purpose per loop                       | A conversation carries its own system prompt, instructions, model, tools, and attachments, assembled from config files with `--cfg` and `extends`. A new conversation sees nothing of another unless that one is attached (`jp://`) or forked.                                                                                                                                                  | Holds. The separate context the post asks for is a new conversation. |
| 5. The codebase is the harness                | Workspace config is files in the repository: `.jp/config.toml`, and the directories `config_load_paths` names. A tool is a config entry naming a command, an MCP server, or a plugin.                                                                                                                                                                                                           | Holds by design.                                                     |
| 6. A loop has to be able to subtract          | Deleting code, features, or obsolete checks is work a loop assigns to `jp`, not a feature of `jp` itself. For the instructions a loop runs under, nothing reports the token cost of a system prompt section, an instruction, or a tool schema.                                                                                                                                                  | Caller's responsibility, except gap 5.                               |
| 7. Fast feedback                              | A tool's result is the only feedback channel back to the model during a turn, and failed calls return an error. `jp` has no hook mechanism around tool calls.                                                                                                                                                                                                                                   | Depends on the tool.                                                 |
| 8. A loop cannot rewrite its own instructions | A conversation pins its config when it is created, so a turn that edits config files does not change the system prompt or instructions it is running under.                                                                                                                                                                                                                                     | Holds, with two openings.                                            |
| 9. Stop triggers and a kill switch            | SIGTERM, or a Ctrl-C that escalates past the interrupt menu, ends the run with exit status 130 and preserves recorded events (RFD 045). Stopping or aborting from the menu, or through a configured `interrupt` action, ends the turn and exits 0. Per-request limits exist for response byte size, stream silence timeout, and retry count. Nothing bounds a turn's tool-call cycles or spend. | Kill switch, yes. Stop trigger, no.                                  |

### Principle 7: where a check can live

For a tool whose command the user wrote, a check can run inside that command and
append its output to the tool result.
For a tool the user cannot wrap, such as an MCP server tool, `jp` provides no
hook.
RFD D22 (draft) sketches a `tool_call.after` event that would fill that role.

These sources don't settle whether it is worth building.
Finding 5 is agreement among practitioners, not measurement, and W-00e1dvx found
that the paper it reviewed doesn't establish that post-edit diagnostics help.

### Principle 8: the two openings

- **Pinning protects a conversation, not the next one.** A turn whose tools can
  write config files changes the initial config of future conversations.
  For the running conversation, an edited config file can still add a tool it
  lacks or fill a setting it left unset; RFD 141 (in discussion) closes that
  gap.
- **RFD 078 (accepted, not built) lets a tool change the running conversation's
  config.** That is its purpose.
  The user confirms each write unless the grant says otherwise, and one path is
  marked sensitive: a tool's own access policy.

## What `jp` tells its caller

A loop decides its next step from what the last run reported.
This is what a program gets back from `jp query` today.

| Question                               | Answer                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Did the run fail?                      | After argument parsing, exit status 0, 1, or 130 (on SIGTERM or when Ctrl-C escalates to shutdown). A usage error exits 2 from `clap` before any turn starts. A turn stopped or aborted from the interrupt menu exits 0.                                                                                                                                                                                                                                |
| Why did it fail?                       | Every runtime failure exits 1. The error `jp` prints names the cause: a stream error carries a `kind` (`RateLimit`, `Timeout`, `Connect`, `Transient`, `InsufficientQuota`, `SubscriptionExhausted`, and others), as a row in text output and as an entry `["kind", "<name>"]` in the `metadata` array of the error record on stderr under `-F json`. The value is the `Debug` name of a Rust enum, and is not part of a documented stability contract. |
| How did a run that exited 0 end?       | Not reported. A turn that finished, one the user stopped or aborted, one the model refused (T-0eyhhgp), and one truncated at the output-token limit (T-0ez6tx1) all exit 0. A command plugin that delegates a turn receives a `query_complete` `outcome` of `finished`, `stopped`, or `aborted`.                                                                                                                                                        |
| Which conversation did `--new` create? | Not reported. `jp conversation fork` prints the new conversation ID; `jp query --new` does not. A caller that sets `JP_SESSION` can continue the conversation without knowing its ID. RFD 050 (in discussion) adds `jp conversation new`, which prints the created ID.                                                                                                                                                                                  |
| How long is the conversation?          | `jp conversation ls -F json` gives an event count.                                                                                                                                                                                                                                                                                                                                                                                                      |
| What did the run cost?                 | Not reported, and not recorded.                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Did a prompt go unanswered?            | Not applicable: in non-interactive mode, `jp` executes tools whose `run` mode is `ask` or `edit` as if approved, routes user questions to the inquiry model, and delivers tool results without review. Only requests for secrets are refused. RFD 049 (in discussion) replaces this behavior with a configurable policy that defaults to refusing.                                                                                                      |

The script this repository uses to run `jp` unattended on JP's own code
illustrates the workarounds these gaps force on a caller.
It scans the last 40 lines of each run's text output for rate-limit and
stream-error strings, finds a new conversation by its title or as the most
recent one in its session, budgets a run in hours, and tells the model in every
prompt that nobody will answer questions.
The first workaround already has a better alternative: under `-F json`, the
error cause is a `kind` entry in the error record's `metadata` rather than
prose.
The other workarounds have no built-in alternative: `jp query --new` does not
print the created ID, and nothing reports spend or allows deferring a prompt.

## Where `jp` is ahead

- **Asking is designed in.** A tool call can wait for approval, a tool can put a
  question to the user or to a model configured to answer for them (RFD 028, RFD
  034), and each inquiry and its answer is an event in the conversation (RFD
  005, RFD 082).
  The sources' loops have a review gate at the end and a kill switch, and
  nothing between.
- **Instructions stay fixed.** Config pinning gives a running conversation the
  property the post's eighth principle asks a loop's designer to arrange.
- **A second opinion is a new conversation.** Finding 3 requires no new
  features: start a conversation with a separate config and model, and attach
  the change.
  `cmd:` attaches a command's output, and `jp://` attaches a conversation.
  `--schema` makes the verdict a typed value a script can read.
- **A correction leaves a record.** Mid-turn replies, inquiry answers, and
  declined tool calls are all recorded in the event stream, where a later
  conversation can inspect them.
  Finding 6 already has its raw material; how to act on it belongs in user
  configuration.
- **A plugin is told how a turn ended.** `jp query` does not expose this outcome
  to shell callers.

## Gaps

1. **Nothing records token usage or cost.**
2. **Nothing bounds a turn.** `TurnState::request_count` is incremented on each
   request and never read.
3. **A run that exits 0 does not report how it ended**, and a failed run reports
   its cause only in an undocumented field.
4. **In non-interactive mode, `jp` decides for the user.** Nothing allows
   deferring a prompt until a user can answer.
5. **Nothing reports the token cost of an instruction or prompt section.**
6. **`jp query --new` doesn't report the conversation it created.**
7. **No hook can inspect calls to tools the user cannot wrap.**

## What not to build

- **A loop runner inside `jp`.** The sources' loops are cron jobs and CI
  workflows around an agent's command line, and `jp` has that command line.
  A command plugin can already delegate turns and interrupt them.
  The missing pieces for external loops are listed in the table above.
- **A built-in reviewer or judge feature.** A separate conversation with its own
  config already serves this role.
- **Anything that merges or ships.** Finding 1 and the post's first principle
  are about a queue `jp` never sees.
- **Tool-call hooks, on this evidence.** See principle 7 above.
- **Another way for a turn to change its own instructions.** RFD 078 is the one
  designed path, and it asks the user.

## Proposals

Ordered by what they unblock.
The first two were filed from W-00e1dvx and gain additional motivation here.

1. **T-0n0pgw6**: record per-response token usage as a conversation event.
   Gap 1.
2. **T-0n0pmyh**: bound a turn's tool-call cycles and notice repeated identical
   calls.
   Gap 2.
   With usage recorded, a spend ceiling belongs beside the cycle cap.
3. **T-23cvvwr**: report how a turn ended from `jp query`.
   Gap 3.
   It consolidates three older tickets that each address part of this problem.
4. **T-23cvvws**: park prompts nobody can answer and resume the turn later.
   Gap 4.
   This is the one proposal that expands what an unattended run can do, and it
   requires the most upfront design (RFD 018, RFD 023).
5. **T-23cvvwv**: show the token cost of each prompt section in `--explain`.
   Gap 5.

T-23cvdnh tracks 3 to 5.
RFD 050 addresses gap 6 and RFD D22 addresses gap 7; neither gets a separate
ticket.

### Notes left in RFDs

- **RFD 049**, **RFD 085**, and **RFD D34** each reference the relevant proposal
  above.
- **RFD 078** lists one sensitive config path, a tool's own access policy.
  The post's eighth principle suggests more: `conversation.tools.*.run`, through
  which a tool could remove another tool's permission prompt,
  `conversation.tools.*.command`, through which it could change what a tool
  executes, and `assistant.system_prompt` and `assistant.instructions`, through
  which a turn could rewrite the rules it runs under.
- **RFD 051** uses the arrangement supported by finding 3: one conversation
  writes while the sub-agent conversations it spawns only read.
  Adding a reviewer profile that receives only the diff, without the writer's
  conversation, would complement its existing researcher and planner profiles.
- **RFD D22** incorporates findings 3 and 5 into its judge design and
  `tool_call.after` event.
