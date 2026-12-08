# Bound the combined size of a cycle's tool responses

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: package=jp_llm
- **Label**: relevant-rfd=115
- **Label**: type=pre-rfd

RFD 115 bounds each tool response on its own: the smaller of the tool's
`size_threshold` (default 256 KB) and any provider ceiling
(`QueryStream::tool_response_ceiling`, 500,000 bytes on the Anthropic ACP flow).
Nothing bounds the combined size of all tool responses in a single cycle.
An assistant message requesting many calls can produce many responses that each
stay within their limit: at the default, 8 calls add 2 MB and 20 add 5 MB.

RFD 115 deliberately omits this (Non-Goals, Alternatives).
The failure it fixes is a single runaway response; several responses that each
fit are calls the user allowed.
A fixed byte budget was rejected because it matches no real limit: 2 MB is more
than most context windows hold.

## Questions for an RFD

- **What the bound is measured against.** The useful limit is the model's
  remaining context window (`ModelDetails::context_window` minus the request so
  far), not a constant.
  That makes this part of fitting a request to the window, which T-0n0pex2 notes
  the query path never does.
  Decide whether this is a piece of that work or a separate mechanism that runs
  before it.
- **What happens when a cycle doesn't fit.** Truncate responses (which, and how
  much), stub the largest ones and say so, ask the user, or end the turn with an
  error naming the calls.
  Truncating responses that each passed their own limit, because of their
  siblings, makes a call's result depend on what else ran.
- **Whether a run-time check is enough.** Responses arrive after the calls ran;
  refusing to release calls whose combined worst case cannot fit is a different
  design.
- **Provider aggregate limits.** RFD 110 reports that several large results in
  one turn can trigger Claude Code's file substitution on the ACP flow, and
  Claude Code documents no aggregate threshold.
  If qualification finds one, a provider could declare it the way it declares a
  per-response ceiling.
- **Overlap with compaction.** RFD D50 (automatic compaction) and the compaction
  policies in RFD 064 already decide what to drop from history; a cycle-level
  bound should reuse that vocabulary rather than invent a second truncation
  policy.

Related: T-0n0pex2, T-0n0nwz3, T-0de0hry.
