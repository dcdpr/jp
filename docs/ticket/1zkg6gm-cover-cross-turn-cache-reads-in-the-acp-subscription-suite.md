# Cover cross-turn cache reads in the ACP subscription suite

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=task

The shared recorded suite's Anthropic subscription cases
(`anthropic_subscription::*`, recorded through Claude Code since T-1ngnv8p) each
run one turn.
None of them shows whether a follow-up turn reads the earlier turns from Claude
Code's prompt cache, which is the behavior T-1s7kt7k is about.

Add multi-turn cases that run more than one turn: attachments on turn 1, a tool
round, and a follow-up turn.
Assert that the follow-up's first request reads the earlier turns from cache,
not only the system prompt and tools.

Moved here from T-1ngnv8p's checklist, which `main` extended after that ticket
closed.
