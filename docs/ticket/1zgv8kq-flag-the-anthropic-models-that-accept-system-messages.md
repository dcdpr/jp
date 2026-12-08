# Flag the Anthropic models that accept system messages

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D31
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD D31, phase 2.

**Starts**: once the RFD is Accepted.
Needs nothing else.

**Not at the same time as** other work in `anthropic.rs`, which is pinned at
2,250 lines (T-1hb8d4j): put new code in a child module.

- [ ] Add `mid_conversation_system` to the model override table for the eleven
      models RFD D31 names, and copy it into `ModelDetails::features`
- [ ] Add `inline-tools-2026-09-15` to the default of
      `providers.llm.anthropic.beta_headers`, and name it in the field's doc
      comment
- [ ] Record a request with the header to a model without the flag
- [ ] Test that a model without the flag, and a `beta_headers` list without the
      header, get the current state
