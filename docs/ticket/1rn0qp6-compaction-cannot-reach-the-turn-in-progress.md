# Compaction cannot reach the turn in progress

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-25
- **Label**: domain=conversation
- **Label**: package=jp_conversation
- **Label**: relevant-rfd=064
- **Label**: relevant-rfd=147
- **Label**: type=pre-rfd

A `Compaction` covers whole turns: its range is `from_turn..=to_turn`.
Nothing can therefore compact content inside the turn that is still running,
however long that turn gets.

Where it shows:

- **Tool results**, today.
  A turn with many tool call cycles sends every earlier result again with each
  request until the turn ends.
- **Resources**, once RFD 147 lands.
  A screenshot loop attaches many images inside one turn, and the resource
  policy cannot strip the older ones until the turn ends.
  Until then only the provider limits of RFD 148 apply, which keep a request
  valid, not small.

This needs a design before it needs code.
What it has to settle:

- [ ] What a range ending inside a turn is addressed by: turn indices cannot
      express it; event IDs (RFD 097) can
- [ ] Whether the change is to `Compaction` ranges for every policy, so that
      reasoning, tool call, and resource policies all gain it, and no policy
      gets a mechanism of its own
- [ ] What triggers a compaction mid-turn: a rule evaluated between tool call
      cycles, the assistant, or a size trigger
- [ ] The prompt cache: every mid-turn compaction rewrites the request from its
      first affected event, so compacting in steps matters
- [ ] How it fits the drafts that deliberately stay out of the running turn: D69
      defers a compaction recorded during a turn until the turn finishes, and
      D50 evaluates its trigger after the turn
- [ ] How an older build treats a range it cannot represent, under RFD 144

Related: T-0n0pex2 (the query path never fits a conversation to the model's
context window).

Out of scope for RFD 147, which adds the resource policy on whole-turn ranges.
