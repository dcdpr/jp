# Record the end-to-end append-only scenario on Fable 5.2

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=D31
- **Label**: type=task
- **Parent**: T-1xt7t6v

The last step of T-1xt7t6v.

**Starts**: after T-1xtdncy, RFD 065 phase 3, and RFD D31 phases 3 and 4.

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
