# Write the ACP model record for the model that answered

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=bug

JP writes the context records Claude Code adds after a session's first prompt so
a follow-up ACP turn reads the earlier turns from the prompt cache (T-1s7kt7k).
The `model` record is built from the requested model (`context::gather` in
`acp/transport.rs::launch`).

When the subscription does not offer the requested version, `drive` picks
another one in the family through `subscription_model` (for example
`claude-fable-5-2` requested, `claude-fable-5-1[1m]` offered).
Claude Code then wrote the first turn's `model` record for the model that
answered, but every later transcript carries the requested model's identity.
Claude Code compares the record field by field, so it treats the context as
changed, and every turn on that conversation writes the history to the cache
again.
The provider guide documents this as a limitation.

The effective model is only known after `session/load`, which reads the
transcript JP has already written, so `launch` cannot learn it for the current
request without an extra adapter connection.
The model that answered an earlier turn is known, though, and is what the first
prompt's `model` record has to name.

JP's conversation events do not store which model produced a response.

- [ ] Record the model that answered each ACP response, from the adapter's
      selected option or the response message's `model`, somewhere the next
      request can read it.
- [ ] Pass the model that answered the conversation's first prompt to
      `context::gather`, falling back to the requested model when none is
      recorded.
- [ ] Add a unit test for a conversation whose recorded model differs from the
      requested one.
- [ ] Remove the fallback limitation from `docs/README/providers.md`.
