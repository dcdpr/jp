# Record the end-to-end append-only scenario on Fable 5.2

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=152
- **Label**: type=task
- **Parent**: T-1xt7t6v

The last step of T-1xt7t6v.

**Starts**: after T-1xtdncy, RFD 065 phase 3, and RFD 152 phases 3 and 4.

Record one conversation against `claude-fable-5-2`, with
`prefix_mismatch_behavior = "error"`:

1. A new conversation with a command attachment whose output differs between
   invocations, and a prompt that makes the model think.
2. A second turn with an extra `--cfg` file that adds an instruction and removes
   a section, and with one tool toggled.
3. A third turn.

<!-- end list -->

- [ ] Every request extends the one before it
- [ ] No request is rejected
- [ ] `input_transformations` is empty on every response
- [ ] Each answer's thinking is sent with the requests after it

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T16:20:57Z

The scenario was built by hand against the API on 2026-12-18, ahead of the code:
one run on `claude-fable-5-2` and one on `claude-opus-5-5`, with
`prefix_mismatch_behavior = "error"`.

| Request                                                                                                                                   | Answer                                               |
| ----------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| A first turn with an attachment on its user message                                                                                       | 200, with thinking                                   |
| A second attachment on the next user message, then one system message with a removal sentence, a new section, and a `tool_addition` block | 200, with a call to the added tool                   |
| The tool result                                                                                                                           | 200                                                  |
| Two more turns, the second with the reasoning produced after the change sent back                                                         | 200, and no `input_transformations`                  |
| The last request again, with the first attachment changed                                                                                 | 400: content before the first thinking block differs |

The model read the later attachment, followed the new section, and stopped
following the removed one.

This ticket records the same conversation through JP.
The hand-built one did not toggle a tool off, and applied no config file.

-----

- **From**: jp
- **Date**: 2026-12-19T05:33:30Z
- **Re**: #1

The same hand-built conversation ran on `claude-fable-5-1`, `claude-sonnet-5-5`,
and `claude-haiku-5-5` on 2026-12-19, with the same answers: every request
accepted with nothing dropped, and the changed first attachment rejected.
All five models with preserved thinking accept it.

Sonnet 5.5 kept following the removed system prompt section (T-1zgv8kr), so this
recording should check on that model too that a removed section stops being
followed.
