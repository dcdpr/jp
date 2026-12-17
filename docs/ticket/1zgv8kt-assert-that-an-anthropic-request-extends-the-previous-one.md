# Assert that an Anthropic request extends the previous one

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=D71
- **Label**: type=task
- **Parent**: T-1xt7t6v

**Starts**: now.
Needs nothing else.

On Claude models with preserved thinking, each request of a conversation has to
be the previous request plus new messages at the end.
Anything else costs the reasoning that follows the difference.
No test checks this today.

Add a helper to the Anthropic provider tests.
Given two `CreateMessagesRequest`s of one conversation, it fails unless:

- the second one's `system` equals the first one's,
- the second one's `tools` equals the first one's, and
- the second one's `messages` start with the first one's.

It names the first difference.

Only `messages` may grow.
`system` and `tools` sit ahead of every message, so a block appended to
`system`, or a tool appended to `tools`, changes what every earlier thinking
block is checked against.
A comparison that lets either field grow at its end would pass both.

- `cache_control` markers are excluded from the comparison: they move between
  requests and are not content.

- A last message that gains blocks at its end counts as extended.

- The helper compares requests JP builds, so it needs no recording.

- T-1zgv8ks later lets `tools` differ by a deferred tool that no message refers
  to, which Anthropic excludes from its check.
  Until then `tools` has to be equal.

- [x] Add the helper

- [x] Use it on two consecutive requests of an unchanged conversation

- [x] Test that it fails for a tool appended at the end of `tools`, for a block
      appended at the end of `system`, and for two tools that swap places

- [x] Pin today's exceptions in tests that expect the helper to fail, each
      naming what removes it: a changed attachment (RFD 065 phase 3), a system
      prompt change (RFD D71 phase 3), a tool change (RFD D71 phase 4)
