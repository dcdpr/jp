# A forced tool call invalidates all earlier reasoning

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=152
- **Label**: type=bug
- **Parent**: T-1zgtyw6

RFD 152, phase 5.

**Starts**: after the fork accepts system messages (T-1zgv8kp) and the models
are flagged (T-1zgv8kq).

**Not at the same time as** other work in `anthropic.rs`.

A forced tool call on a Claude model with preserved thinking is answered without
any of the conversation's earlier reasoning, and the reasoning of that answer is
dropped from every later request.
Since T-1xtdncy the API drops the blocks that fail its check; before it, the
request was rejected and repaired.

The tool is forced through `assistant.tool_choice`.
`jp query -u` does not reach the provider today (T-1z1pqeb).

These models reject a forced `tool_choice` while thinking, so `create_request`
sends `tool_choice: auto` and adds an instruction (`IMPORTANT: You MUST call the
tool named ...`) to top-level `system`, for that request only.
`system` then differs from what every earlier thinking block was produced after.

When the model does not call the tool, `soft_force_retry` and `force_tool_retry`
add its answer and a retry prompt to the request in memory.
The prompts are not stored, so the reasoning of the first answer and of each
retry fails on the next request as well.

## Checked

Against `claude-fable-5-2` on 2026-12-08, with
`thinking.block_binding.prefix_mismatch_behavior = "error"`:

| Request                                                              | Answer                                                                                                         |
| -------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| The instruction in top-level `system`, after a turn with thinking    | 400, naming the first thinking block: ``The `system` prompt differs from the one this block was created with`` |
| The instruction as a `role: system` message at the end of `messages` | 200, with the tool call                                                                                        |
| The tool result, with the thinking of that answer                    | 400                                                                                                            |
| The tool result, without it                                          | 200, with no thinking block                                                                                    |
| The next turn                                                        | 200, with thinking, and no `input_transformations`                                                             |

## Fix

- On a model with `mid_conversation_system`, send the instruction as the last
  `role: system` message of the request.
  A model without the flag keeps the instruction in `system`; none of those
  models runs the check.
- Record the reasoning of the answer to such a request, and of each retry,
  without its signature.
  `convert_event` omits unsigned reasoning from every request, so it is shown
  and stored, and not sent back.

The request that returns the tool result is then sent without the reasoning that
led to the call.
Anthropic's docs say such a request may run without thinking, and the checked
one did.

- [ ] Add a test with the helper of T-1zgv8kt: a request with a forced tool
      extends the one before it, apart from its last message
- [ ] Send the instruction as the last system message on a flagged model
- [ ] Once RFD 105 phase 2 carries the definition of a forced tool that no state
      offers, define that tool in a `tool_addition` block of the same message,
      and record a request that forces a disabled tool: the form has not been
      sent to the API
- [ ] Record the reasoning of the answer and of each retry without its signature
- [ ] Record on Fable 5.2: a turn with thinking, a forced tool call with its
      tool result, and a next turn, with no rejected request
