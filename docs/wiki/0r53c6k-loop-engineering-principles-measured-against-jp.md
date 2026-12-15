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
  establish, how the `jp` binary compares as the program such a loop runs, and
  the proposals that produced.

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
So this page asks two things of it: which of the principles already hold inside
one `jp query`, and what `jp` gives a program that calls it again and again.

JP here means the `jp` binary.
This repository's own setup is not part of it: the config files under
`.jp/config/`, the tool commands under `.config/jp/tools/`, and the script under
`.config/loop/` that runs `jp` unattended on JP's own code.
None of that reaches someone who installs JP.
The script appears once below, as a witness to what a caller of `jp` works
around.

The proposals this produced are filed separately and listed at the bottom.

## Sources

- **The post.** A practitioner's checklist: backpressure, avoid cycles, close
  the loop, one purpose per loop, the codebase is the harness, a loop has to be
  able to subtract, slow feedback makes a loop unstable, a loop cannot rewrite
  its own instructions, stop triggers and a kill switch.
  Its throughput formula, `T = C / (1 - A)` (reviews a day over one minus the
  share of changes merged unreviewed), is an identity, not a finding.
- **The author's cold-read data** (<https://jonathannen.com/cold-cases/>). 1,894
  pull requests, each described from its diff by an agent that never saw the
  description, then graded on how well the two agree.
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
- **arXiv 2602.07900** (<https://arxiv.org/abs/2602.07900>). 5,000 agent runs on
  SWE-bench Verified, with prompts that encourage or discourage writing tests.
  It is the one controlled study the thread cites.
- **The thread.** Two accounts from people building a "software factory", one
  from someone who watched one fail, and a long argument about test-driven
  development.
  Anecdote, quoted where a claim rests on it.

## What the sources establish

1. **Output is limited by what the reviewer clears, and the limit is a number
   the loop checks.** The post caps each loop's open pull requests.
   HumanLayer's loops stacked up duplicate and conflicting pull requests
   whenever the team was away, until each loop refused to run while one of its
   own was open.
2. **Small changes are reviewed better.** In the cold-read data, 2.4% of changes
   of ten lines or fewer were graded C or worse on agreement between description
   and diff, against 39.5% of changes above a thousand lines.
   HumanLayer's controller picks the smallest remaining item.
3. **A reviewer with a clean context finds what the writer can't, as long as
   only one agent writes.** Cognition reports its reviewer finding two bugs on
   average in each pull request its own agent wrote, and working best when the
   two share nothing beforehand.
   The writer then weighs each finding against what the user asked for, or the
   two loop.
   The post reviews on a different model from the one that wrote.
4. **A change and its description mostly disagree by omission.** Of the
   cold-read mismatches that mattered, 242 were things the diff did and the
   description left out, 97 were contradictions, and 21 were claims with nothing
   in the diff behind them.
   The author notes that a study of 23,247 agent pull requests found the
   opposite emphasis, so this is one team's distribution.
5. **A check's message is a prompt.** The post runs lint rules after every file
   write and words each error as what is wrong, why, and what to do.
   A course lesson on harness engineering
   (<https://abhishekashtekardev.github.io/harness-engineering/course/11-feedback-verification-and-steering/>)
   attributes the same practice to Birgitta Böckeler and to OpenAI, and adds two
   rules from HumanLayer: say nothing on success, and never show the agent a
   flaky check.
   Practitioners agree on this; none of them measured it.
6. **A correction changes the instructions, and someone other than the corrected
   loop makes the change.** The post changes the prompt, skill, or lint rule
   that let a mistake through.
   At HumanLayer a review comment makes the agent fix the pull request and also
   update a feedback file in version control, which later runs load and a person
   can read and revert.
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

- **That a loop beats a developer working with one agent.** The account in 8
  suspects its system is "currently slower" than doing the work by hand with an
  agent, and the failed factory shipped thousands of pull requests "with almost
  no substance".
  Nobody offers a comparison.
- **That merging without review is safe in general.** The author's own
  explanation is trusted tests, cheap deploys, easy rollback, and dashboards:
  "the agent had little to do with it"
  (<https://jonathannen.com/start-with-one/>).
- **That tests an agent writes are a useful check.** In arXiv 2602.07900,
  prompting agents to write tests, or not to, moved the number of resolved tasks
  by 0 to 13 out of 500, none of it significant, while token use changed
  substantially for three of four models.
- **That the scaffolding outlasts the models.** Several commenters report
  replacing loop machinery with a written rubric on current models.
- **The post's headline numbers.** 100 and 200 pull requests a day are stated,
  not shown.

## How `jp` compares

Each row says what the binary does today.
A design that is not built is named with its RFD and status.

| Principle                                     | `jp` today                                                                                                                                                                                                                                     | Verdict                                                              |
| --------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| 1. Backpressure                               | Nothing. The limit is how much unreviewed work a user will accept, and only the program that starts the runs can count it.                                                                                                                     | Not `jp`'s to hold.                                                  |
| 2. One owner per output                       | One writer per conversation, through a lock held across processes (RFD 020). What a tool may read and write can be declared in its config (`access`, RFD 076), for the tool to enforce.                                                        | Holds for what `jp` owns.                                            |
| 3. Close the loop                             | A turn is a durable stream of events: requests, responses, tool calls and their results, inquiries and their answers, config deltas. Absent from it: token usage, cost, and why a response ended.                                              | The record exists. The measurements don't.                           |
| 4. One purpose per loop                       | A conversation carries its own system prompt, instructions, model, tools, and attachments, assembled from config files with `--cfg` and `extends`. A new conversation sees nothing of another unless that one is attached (`jp://`) or forked. | Holds. The separate context the post asks for is a new conversation. |
| 5. The codebase is the harness                | Workspace config is files in the repository: `.jp/config.toml`, and the directories `config_load_paths` names. A tool is a config entry naming a command, an MCP server, or a plugin.                                                          | Holds by design.                                                     |
| 6. A loop has to be able to subtract          | Compaction shrinks what a conversation sends (RFD 064). Nothing reports what a system prompt section, an instruction, or a tool's schema costs to send.                                                                                        | Gap.                                                                 |
| 7. Fast feedback                              | A tool's result is the one channel back to the model inside a turn, and a failed call arrives as an error. Nothing runs around a tool call.                                                                                                    | Depends on the tool.                                                 |
| 8. A loop cannot rewrite its own instructions | A conversation pins its config when it is created, so a turn that edits config files does not change the system prompt or instructions it is running under.                                                                                    | Holds, with two openings.                                            |
| 9. Stop triggers and a kill switch            | Ctrl-C or SIGTERM ends the run with status 130 and keeps what was recorded (RFD 045). Limits exist per request: bytes in a response, seconds of stream silence, retries. Nothing limits a turn's tool-call cycles or its spend.                | Kill switch, yes. Stop trigger, no.                                  |

### Principle 7: where a check can live

For a tool whose command the user wrote, a check can run inside that command and
add to its result.
For a tool the user can't wrap, such as an MCP server's, `jp` has no place for
one.
RFD D22 (draft) sketches a `tool_call.after` event that would be that place.

These sources don't settle whether it is worth building.
Finding 5 is agreement among practitioners, not measurement, and W-00e1dvx found
that its paper doesn't establish that post-edit diagnostics help.

### Principle 8: the two openings

- **Pinning protects a conversation, not the next one.** A turn whose tools can
  write config files changes what later conversations start with.
  For the running conversation, an edited config file can still add a tool it
  lacks or fill a setting it left unset; RFD 141 (in discussion) ends that.
- **RFD 078 (accepted, not built) lets a tool change the running conversation's
  config.** That is its purpose.
  The user confirms each write unless the grant says otherwise, and one path is
  marked sensitive: a tool's own access policy.

## What `jp` tells its caller

A loop decides its next step from what the last run reported.
This is what a program gets back from `jp query` today.

| Question                               | Answer                                                                                                                                                                                                                                                                                                                                                                        |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Did the run fail?                      | Exit status 0, 1, or 130 for an interrupt.                                                                                                                                                                                                                                                                                                                                    |
| Why did it fail?                       | The status is 1 for every cause. The error `jp` prints names it: a stream error carries a `kind` (`RateLimit`, `Timeout`, `Connect`, `Transient`, `InsufficientQuota`, `SubscriptionExhausted`, and others), as a row in text output and as a field of the error record on stderr under `-F json`. The value is the `Debug` name of a Rust enum, and no document promises it. |
| How did a run that exited 0 end?       | Not reported. A turn that finished, one the user stopped or aborted, one the model refused (T-0eyhhgp), and one cut off at the output limit (T-0ez6tx1) all exit 0. A command plugin that delegates a turn is told more: its `outcome` is `finished`, `stopped`, or `aborted`.                                                                                                |
| Which conversation did `--new` create? | Not reported. `jp conversation fork` prints the ID of what it creates; `jp query --new` does not. A caller that sets `JP_SESSION` can continue the conversation without knowing its ID. RFD 050 (in discussion) adds `jp conversation new`, which prints one.                                                                                                                 |
| How long is the conversation?          | `jp conversation ls -F json` gives an event count.                                                                                                                                                                                                                                                                                                                            |
| What did the run cost?                 | Not reported, and not recorded.                                                                                                                                                                                                                                                                                                                                               |
| Did a prompt go unanswered?            | It can't. With nobody to ask, `jp` runs a tool whose `run` mode is `ask` or `edit` as if approved, has the inquiry model answer a question meant for the user, and delivers a result that was to be reviewed. Only a request for a secret is refused. RFD 049 (in discussion) makes this a policy, and defaults it to refusing.                                               |

The script this repository uses to run `jp` unattended on JP's own code shows
what these answers cost a caller.
It reads the last 40 lines of each run's text output for rate-limit and
stream-error wording, finds a new conversation by listing conversations and
matching the title it gave, budgets a run in hours, and tells the model in every
prompt that nobody will answer questions.
The first has a better answer already: under `-F json` the cause is a field, not
prose.
The others have none.

## Where `jp` is ahead

- **Asking is designed in.** A tool call can wait for approval, a tool can put a
  question to the user or to a model configured to answer for them (RFD 028, RFD
  034), and each inquiry and its answer is an event in the conversation (RFD
  005, RFD 082).
  The sources' loops have a review gate at the end and a kill switch, and
  nothing between.
- **Instructions hold still.** Config pinning gives a running conversation the
  property the post's eighth principle asks a loop's designer to arrange.
- **A second opinion is a new conversation.** Finding 3 needs nothing built: a
  conversation under another config and another model, with the change attached.
  `cmd:` attaches a command's output, and `jp://` attaches a conversation.
  `--schema` makes the verdict a typed value a script can read.
- **A correction leaves a record.** A reply sent mid-turn, an answer to an
  inquiry, and a declined tool call are each in the event stream, where a later
  conversation can read them.
  Finding 6 has its raw material; what a user does with it is their own config.
- **A plugin is told how a turn ended.** The same value is not passed on by `jp
  query`.

## Gaps

1. **Nothing records token usage or cost.**
2. **Nothing bounds a turn.** `TurnState::request_count` is incremented on each
   request and never read.
3. **A run that exits 0 doesn't say how it ended**, and a failed one says why
   only in a field nothing promises.
4. **With nobody to ask, `jp` decides for the user.** Nothing lets the question
   wait.
5. **Nothing shows what an instruction costs to send.**
6. **`jp query --new` doesn't report the conversation it created.**
7. **Nothing can check a call to a tool the user can't wrap.**

## What not to build

- **A loop runner inside `jp`.** The sources' loops are cron jobs and CI
  workflows around an agent's command line, and `jp` has that command line.
  A command plugin can already delegate turns and interrupt them.
  What a loop lacks is in the table above.
- **A reviewer or judge feature.** A new conversation with its own config is
  one.
- **Anything that merges or ships.** Finding 1 and the post's first principle
  are about a queue `jp` never sees.
- **Tool-call hooks, on this evidence.** See principle 7 above.
- **Another way for a turn to change its own instructions.** RFD 078 is the one
  designed path, and it asks the user.

## Proposals

Ordered by what they unblock.
The first two were filed from W-00e1dvx and gain a second reason here.

1. **T-0n0pgw6**: record per-response token usage as a conversation event.
   Gap 1.
2. **T-0n0pmyh**: bound a turn's tool-call cycles and notice repeated identical
   calls.
   Gap 2.
   With usage recorded, a spend ceiling belongs beside the cycle cap.
3. **T-23cvvwr**: report how a turn ended from `jp query`.
   Gap 3.
   It gathers three older tickets that each ask a piece of the question.
4. **T-23cvvws**: park prompts nobody can answer and resume the turn later.
   Gap 4.
   The one proposal that changes what an unattended run can do, and the one with
   the most design in front of it (RFD 018, RFD 023).
5. **T-23cvvwv**: show the token cost of each prompt section in `--explain`.
   Gap 5.

T-23cvdnh tracks 3 to 5.
Gap 6 is RFD 050's to close and gap 7 is RFD D22's; neither gets a ticket.

### Notes left in RFDs

- **RFD 049**, **RFD 085**, and **RFD D34** each point at the proposal above
  that touches them.
- **RFD 078** lists one sensitive config path, a tool's own access policy.
  The post's eighth principle suggests more: `conversation.tools.*.run`, through
  which a tool could remove another tool's permission prompt,
  `conversation.tools.*.command`, through which it could change what a tool
  executes, and `assistant.system_prompt` and `assistant.instructions`, through
  which a turn could rewrite the rules it runs under.
- **RFD 051** has the arrangement finding 3 supports: one conversation writes,
  and the ones it starts only read.
  A reviewer profile, given the change and none of the writer's conversation,
  would be a third beside its researcher and planner.
- **RFD D22** gets findings 3 and 5 as input to its judges and its
  `tool_call.after` event.
