# Record attached resources on the chat request

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_conversation
- **Label**: package=jp_llm
- **Label**: relevant-rfd=065
- **Label**: type=task
- **Parent**: T-1zgtyw4

RFD 065, phase 3.

**Starts**: after the handler change (phases 1 and 2) and after `format` entries
are read (RFD 144 step 1).

**Not at the same time as** RFD 105 phases 1 and 2: all three rewrite
`ThreadParts` and the request building of the eight providers.
RFD 105 phase 1 goes first.

Attached resources are recorded once, on the `ChatRequest` of the turn that
attached them, and each provider renders them in that request's message.
The first user message of a conversation then stops changing between
invocations.

- [ ] Add `resources` to `ChatRequest`, and read and write both stored forms of
      `content`
- [ ] Add fixtures of requests as stored today, loaded and written back byte for
      byte
- [ ] Write the `request-blocks` requirement with the first request that has
      resources
- [ ] Resolve a declaration only when its URI is absent from the stream or
      `--attach` names it
- [ ] Render each request's resources in its own message in all eight providers,
      and remove `attachments` from `Thread` and `ThreadParts`
- [ ] Read the inquiry backend's resources from its stream

Done when a conversation with a `cmd://date` attachment, continued on a later
day, sends a first user message identical to the one it sent on the first day.
