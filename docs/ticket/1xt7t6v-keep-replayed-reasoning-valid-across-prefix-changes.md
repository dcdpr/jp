# Keep replayed reasoning valid across prefix changes

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-05
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: llm-provider=openai
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=152
- **Label**: type=tracking

Claude models with preserved thinking bind each replayed `thinking` block to the
`system`, `tools`, and messages that preceded it when it was produced.
JP changes that content in a running conversation in several ways.
On Claude Fable 5.2 each such change costs a rejected request (`The block is
bound to a different conversation`) and the reasoning produced after the change.
Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5 may answer instead, and the model
then reads reasoning about content that has since changed.

The repair in #1416 keeps conversations running: one rejected request per
change, and a notice.
This ticket tracks the fix, which is to stop changing what a request already
sent.

## Approach

Decided on 2026-12-08:

- **Each Anthropic request extends the one before it.** Config changes are
  appended as messages (RFD 105, RFD 152), and attachments are recorded on the
  turn that attached them (RFD 065).
- **Removed system text is never retracted.** It stays in the request, followed
  by a sentence that says it was removed.
  There is no setting for this.
  A summary that opens the conversation is what clears it (RFD 105).
- **What still fails Anthropic's check is dropped by the API** (T-1xtdncy).
- **JP adds the beta headers itself**, to the requests that depend on them, as
  it does for fast mode.
  They are not in `providers.llm.anthropic.beta_headers`, and no setting turns
  them off.
- **Nothing provider-specific is stored.** The changes are derived from the
  config deltas a conversation already holds.
  The one addition to a stored conversation is the attached resources of RFD
  065.
- **Other providers keep building their request from the current state.**
- **Existing conversations only have to keep working.** They lose their earlier
  reasoning once.
- **The Claude Mythos models are out of scope.** JP does not test or support
  them.

## What changes a request

| What JP changes                                                             | State                                                                                     |
| --------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| An attachment whose content changes, or one added later                     | Fixed (T-24t2b2p)                                                                         |
| The `Tool Usage` section appearing or disappearing                          | Fixed: the section is removed (T-1zgv8kv)                                                 |
| A response continued, or started over, after a stream error or an interrupt | Fixed on the API route (T-1zha804, T-23tak9m); open on the subscription route (T-250xxaf) |
| System prompt text added or removed with `--cfg` or `jp config set`         | Open: RFD 152 phase 3                                                                     |
| A tool enabled or disabled                                                  | Open: RFD 152 phase 4                                                                     |
| A forced tool call (`assistant.tool_choice` names a tool)                   | Open: T-1zha805 (RFD 152 phase 5)                                                         |
| A compaction, a JP release that rewords a tool, a model or account switch   | Not fixed: the API drops the reasoning                                                    |
| A reasoning effort change                                                   | Nothing is lost: effort is outside the check                                              |

## Work

What is left, in start order.
The items of an RFD start once that RFD is Accepted.

| Item                                                | Ticket    | Starts after                    |
| --------------------------------------------------- | --------- | ------------------------------- |
| Fork: system role and tool blocks (RFD 152 phase 1) | T-1zgv8kp | Nothing                         |
| Model flag (RFD 152 phase 2)                        | T-1zgv8kq | Nothing                         |
| System and parameter directives (RFD 105 phase 1)   | T-1zgv8km | Nothing                         |
| Continuation rules on the subscription route        | T-250xxaf | Nothing                         |
| Forced tool call (RFD 152 phase 5)                  | T-1zha805 | T-1zgv8kp, T-1zgv8kq            |
| Tool directives and definitions (RFD 105 phase 2)   | T-1zgv8kn | T-1zgv8km                       |
| Appended system text (RFD 152 phase 3)              | T-1zgv8kr | T-1zgv8km, T-1zgv8kp, T-1zgv8kq |
| System text on the subscription route               | T-1va4c21 | T-1zgv8km                       |
| Appended tool changes (RFD 152 phase 4)             | T-1zgv8ks | T-1zgv8kn, T-1zgv8kr            |
| Record the end-to-end scenario on Fable 5.2         | T-1zgv8kw | T-1zgv8kr, T-1zgv8ks            |

The RFD items sit under their RFD's tracking ticket: T-1zgtyw4 (RFD 065),
T-1zgtyw5 (RFD 105), and T-1zgtyw6 (RFD 152).

### Not at the same time

- **T-1zgv8km and T-1zgv8kn** both rewrite `ThreadParts` and the request
  building of the eight providers, so they run one after the other.
- **T-1zgv8km, T-1zgv8kn, T-1zgv8kq, T-1zha805, T-1zgv8kr, and T-1zgv8ks** all
  edit `anthropic.rs`, which is pinned at 2,250 lines (T-1hb8d4j).
  New code goes in child modules, and two of these in flight will still
  conflict.
- **#1473** (schema adaptation per provider) rewrites the same provider code,
  and merges after this work.

### Later

- T-1wdagd3: the older rejection kinds still strip one turn per rejected
  request.
  No conversation reproduces them today.
- D63 (system prompt as a list).
  Until its first three phases land, a config file that appends to
  `assistant.system_prompt` makes RFD 152 phase 3 send the whole prompt again.
- D46 (OpenAI), parked.
- Reasoning effort as appended messages.
- T-256gv0n: record an MCP tool's definition with the conversation, so a server
  that changes it, or that no longer runs, does not change what an earlier
  request sent.
- T-24ypcm2: attachments that are read again on each turn.
  Until then an attachment such as `cmd://date` keeps the content of the turn
  that attached it.
- T-26e7tdz: tool changes on the subscription route, where Claude Code rebuilds
  `tools`.
- T-26e7vns: a forced tool call on the subscription route.

## Done when

A new Fable 5.2 conversation with a `cmd://date` attachment is continued the
next day with an extra `--cfg` file and a tool toggled, every request extends
the one before it, and the API reports no dropped reasoning (T-1zgv8kw).

## Done so far

- #920: bounded the provider rebuild loop.
- #1040, #1041: repair patches recorded as overlays.
- #1311: stripped reasoning is omitted from the request instead of sent as text.
- #1371, #1396: OpenAI reports the reasoning it removed (T-1mnmqbx).
- #1416: Anthropic repairs a mismatch in one rejected request (T-1p4mce7).
- #1441: a test helper checks that a request extends the previous one
  (T-1zgv8kt).
- #1442: the `Tool Usage` section is removed (T-1zgv8kv).
- #1444: the API drops thinking that no longer matches (T-1xtdncy).
- #1457: the reasoning of a continued response is recorded without its signature
  (T-1zha804).
- #1458: a request with thinking off sends only the current turn's thinking
  (T-0q1k0j4).
- #1496: a response that starts over no longer replays the failed attempt's
  thinking (T-23tak9m).
- #1497: attachments are recorded on the turn that attaches them (T-24t2b2p).
- #1498: Claude Code sends system messages on the subscription route (T-1va4c21,
  in part).

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
- https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
