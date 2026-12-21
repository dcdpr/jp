# Flag the Anthropic models that accept system messages

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=152
- **Label**: type=task
- **Parent**: T-1zgtyw6

RFD 152, phase 2.

**Starts**: once the RFD is Accepted.
Needs nothing else.

**Not at the same time as** other work in `anthropic.rs`, which is pinned at
2,250 lines (T-1hb8d4j): put new code in a child module.

- [ ] Add `mid_conversation_system` to the eight models RFD 152 names in the
      model override table (Fable 5.2, Fable 5.1, Fable 5, Opus 5.5, Opus 5,
      Opus 4.8, Sonnet 5.5, and Haiku 5.5), and copy it into
      `ModelDetails::features`
- [ ] Test that a model without the flag gets the current state

The `inline-tools-2026-09-15` header is not part of this ticket.
JP adds it to the requests that depend on it, which T-1zgv8ks builds.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T16:13:26Z

The eight models are checked, on 2026-12-18 with an API key: one request of each
kind per model, with the model's default thinking.

| Model               | A `role: system` text message | A `tool_addition` block, with `inline-tools-2026-09-15`          |
| ------------------- | ----------------------------- | ---------------------------------------------------------------- |
| `claude-fable-5-2`  | 200                           | 200                                                              |
| `claude-fable-5-1`  | 200                           | 200                                                              |
| `claude-fable-5`    | 200                           | 200                                                              |
| `claude-opus-5-5`   | 200                           | 200                                                              |
| `claude-opus-5`     | 200                           | 200                                                              |
| `claude-opus-4-8`   | 200                           | 200                                                              |
| `claude-sonnet-5-5` | 200                           | 200                                                              |
| `claude-haiku-5-5`  | 200                           | 200                                                              |
| `claude-sonnet-5`   | 200                           | 400: `tool_addition/tool_removal is not supported on this model` |

Every model that answered followed the system text and called the offered tool.

Claude Sonnet 5 gets no flag.
It accepted the system text message, although Anthropic's docs list it as not
supporting one, and rejected the tool block.
