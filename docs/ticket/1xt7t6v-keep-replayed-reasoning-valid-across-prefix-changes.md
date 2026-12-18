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
- **Label**: relevant-rfd=D71
- **Label**: type=tracking

Claude models with preserved thinking bind each replayed `thinking` block to the
`system`, `tools`, and messages that preceded it when it was produced.
JP changes that content in a running conversation in several ways.
On Claude Fable 5.2, Mythos 5.2, and Mythos 5.1 each such change costs a
rejected request (`The block is bound to a different conversation`) and the
reasoning produced after the change.
Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5 may answer instead, and the model
then reads reasoning about content that has since changed.

The repair in #1416 keeps conversations running: one rejected request per
change, and a notice.
This ticket tracks the fix, which is to stop changing what a request already
sent.

## Approach

Decided on 2026-12-08:

- **Each Anthropic request extends the one before it.** Config changes are
  appended as messages (RFD 105, RFD D71), and attachments are recorded on the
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

## What changes a request today

| What JP changes                                                           | Fixed by                                     |
| ------------------------------------------------------------------------- | -------------------------------------------- |
| An attachment whose content changes, or one added later                   | RFD 065 phase 3                              |
| System prompt text added or removed with `--cfg` or `jp config set`       | RFD D71 phase 3                              |
| A tool enabled or disabled                                                | RFD D71 phase 4                              |
| The `Tool Usage` section appearing or disappearing                        | T-1zgv8kv, which removes the section         |
| A compaction, a JP release that rewords a tool, a model or account switch | Not fixed: the API drops the reasoning       |
| A forced tool call (`-u`)                                                 | T-1zha805 (RFD D71 phase 5)                  |
| A response continued after a stream error or an interrupt                 | T-1zha804                                    |
| A reasoning effort change                                                 | Nothing is lost: effort is outside the check |

## Work

In start order.
The items of an RFD start once that RFD is Accepted.

| Item                                                | Ticket    | Starts after                               |
| --------------------------------------------------- | --------- | ------------------------------------------ |
| Let the API drop thinking that no longer matches    | T-1xtdncy | Nothing                                    |
| Test helper: a request extends the previous one     | T-1zgv8kt | Nothing                                    |
| Remove the `Tool Usage` section                     | T-1zgv8kv | Nothing                                    |
| A continued response's reasoning                    | T-1zha804 | Nothing                                    |
| Read `format` entries (RFD 144 step 1)              | T-1zgv72t | Nothing                                    |
| The `jp_content` crate (RFD 149 phase 1)            | T-1zgv72v | Nothing                                    |
| Fork: system role and tool blocks (RFD D71 phase 1) | T-1zgv8kp | Nothing                                    |
| Model flag and header (RFD D71 phase 2)             | T-1zgv8kq | Nothing                                    |
| Thinking off: only the current turn's thinking      | T-0q1k0j4 | T-1xtdncy                                  |
| Forced tool call (RFD D71 phase 5)                  | T-1zha805 | T-1zgv8kp, T-1zgv8kq                       |
| Handlers return `Resource` (RFD 065 phases 1 and 2) | T-1zgv8kj | T-1zgv72v                                  |
| Resources on the chat request (RFD 065 phase 3)     | T-1zgv8kk | T-1zgv8kj                                  |
| System and parameter directives (RFD 105 phase 1)   | T-1zgv8km | T-1zgv8kv, T-1zgv8kk                       |
| Tool directives and the catalogue (RFD 105 phase 2) | T-1zgv8kn | T-1zgv8km                                  |
| Appended system text (RFD D71 phase 3)              | T-1zgv8kr | T-1zgv8kt, T-1zgv8km, T-1zgv8kp, T-1zgv8kq |
| Appended tool changes (RFD D71 phase 4)             | T-1zgv8ks | T-1zgv8kn, T-1zgv8kr                       |
| Record the end-to-end scenario on Fable 5.2         | T-1zgv8kw | T-1xtdncy, T-1zgv8kk, T-1zgv8kr, T-1zgv8ks |

T-24t2b2p carries out T-1zgv72v, T-1zgv8kj, and T-1zgv8kk in one branch.
It starts now, without waiting for RFDs 149, 065, and 144 to be accepted, and it
leaves `format` entries (T-1zgv72t) off the attachment path.

The RFD items sit under their RFD's tracking ticket: T-1zgtyw2 (RFD 144),
T-1zgtyw3 (RFD 149), T-1zgtyw4 (RFD 065), T-1zgtyw5 (RFD 105), and T-1zgtyw6
(RFD D71).

### Not at the same time

- **T-1zgv8km, T-1zgv8kk, and T-1zgv8kn** all rewrite `ThreadParts` and the
  request building of the eight providers.
  T-1zgv8kk goes first, as part of T-24t2b2p; the other two follow one at a
  time.
- **T-1xtdncy, T-1zha804, T-0q1k0j4, T-1zgv8kk, T-1zgv8kq, T-1zha805, T-1zgv8kr,
  and T-1zgv8ks** all edit `anthropic.rs`, which is pinned at 2,250 lines
  (T-1hb8d4j).
  New code goes in child modules, and two of these in flight will still
  conflict.
- **T-1xtdncy and T-1zgv8kp** both edit the fork's `types.rs`.

### Later

- T-1wdagd3: the older rejection kinds still strip one turn per rejected
  request.
  No conversation reproduces them today.
- T-1va4c21: the subscription route, where Claude Code builds the request.
- D63 (system prompt as a list), which makes a change to the prompt send only
  the new entry.
- D46 (OpenAI), parked.
- Reasoning effort and MCP tool definitions as appended messages.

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

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/change-tools-or-instructions
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
- https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
