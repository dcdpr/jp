# Anthropic context editing checks a nonexistent beta header

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=bug

`BetaFeatures::context_editing()` in `anthropic.rs` looks for
`context-editing-2025-06-27` in `providers.llm.anthropic.beta_headers`.
Anthropic's header is `context-management-2025-06-27`, and its docs name no
other.
The check has used the wrong name since #271 (2025-10-08).

A config that sets the documented header therefore sends the header and no
`context_management` field, and context editing never runs.
This workspace's `.jp/config.toml` is one such config.

## Fixing the name changes behavior

With the name fixed, `create_request` sends `context_management` for every
config that sets the header.
Without a `context_management` model parameter it sends the default edit,
`clear_tool_uses_20250919`.
Anthropic then replaces older tool results with a placeholder once a request
passes the trigger (100,000 input tokens by default), and the prompt cache is
invalidated from the first cleared result.

Open question: should the header alone turn on the default edit, or only an
explicit `context_management` parameter?

## Work

- [ ] Answer the question above
- [ ] Match `context-management-2025-06-27`
- [ ] Test that a request with the header carries `context_management`
- [ ] Use the documented name in `test_assign_beta_headers`

Source: https://platform.claude.com/docs/en/build-with-claude/context-editing
