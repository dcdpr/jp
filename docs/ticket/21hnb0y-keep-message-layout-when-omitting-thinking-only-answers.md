# Keep message layout when omitting thinking-only answers

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-12
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=078
- **Label**: relevant-rfd=105
- **Label**: type=follow-up

**Starts**: when a config delta can land between a tool call and its result in
one turn, as a tool that changes the config (RFD 078) or a parameter directive
(RFD 105) would allow.

A request with thinking off to a model with preserved thinking omits the
thinking of earlier turns (`anthropic/thinking_off.rs`, T-0q1k0j4).
An earlier answer containing only a signed thinking block leaves an empty
assistant message.
`remove_empty_assistant_messages` removes that message and merges the adjacent
user messages.

If the current turn produced its thinking with reasoning enabled against the
unmerged messages, and reasoning is then turned off before its tool result is
sent, the follow-up request has a different message layout from the prefix the
thinking block was bound to.
Anthropic exempts omitted thinking blocks from the prefix check; whether it also
ignores the removed role boundary is not known.
If it does not, the kept block fails the check: Sonnet 5.5 and other models that
allow mismatches still answer, passing the block to the model and reporting it
as `thinking_mismatch_allowed`.

Raised in review of #1458.

## Currently unreachable

- `jp query` records its config delta when the invocation starts, before the
  turn's `ChatRequest`.
- A tool call left without a result by an interrupt gets a synthetic result
  (`sanitize_orphaned_tool_calls`), so the next invocation opens a new turn, and
  that turn's request omits the thinking behind the call too.
- Restarting a turn on another model trims the turn, and an inquiry adds its
  delta before a new turn of its own.
- A turn with reasoning off throughout produced its thinking against the merged
  layout already, so the request with the tool result matches it.

A thinking-only assistant message also requires an interrupt or a `max_tokens`
truncation after the thinking block ends and before any text is emitted.

## Fix

Keep the thinking block in any earlier assistant message that has no other
content, and remove `remove_empty_assistant_messages`.
Every request then preserves the same message layout.
A kept thinking-only block can still fail the prefix check if its own prefix
changed, matching the behavior before T-0q1k0j4.

- [ ] Record on Sonnet 5.5, with the beta header: a thinking-only answer, a turn
      that thinks and calls a tool with reasoning on, and the tool result with
      reasoning off; read `input_transformations`
- [ ] If the merged layout triggers a mismatch, keep thinking-only messages and
      remove the merge
