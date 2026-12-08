# Assert that an Anthropic request extends the previous one

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D31
- **Label**: type=task
- **Parent**: T-1xt7t6v

**Starts**: now.
Needs nothing else.

On Claude models with preserved thinking, each request of a conversation has to
be the previous request plus new messages at the end.
Anything else costs the reasoning that follows the difference.
No test checks this today.

Add a helper to the Anthropic provider tests: given two `CreateMessagesRequest`s
of one conversation, it fails unless the second one's `system`, `tools`, and
`messages` start with the first one's, and it names the first difference.

- `cache_control` markers are excluded from the comparison: they move between
  requests and are not content.

- A last message that gains blocks at its end counts as extended.

- The helper compares requests JP builds, so it needs no recording.

- [ ] Add the helper

- [ ] Use it on two consecutive requests of an unchanged conversation

- [ ] Pin today's exceptions in tests that expect the helper to fail, each
      naming what removes it: a changed attachment (RFD 065 phase 3), a system
      prompt change (RFD D31 phase 3), a tool change (RFD D31 phase 4)
