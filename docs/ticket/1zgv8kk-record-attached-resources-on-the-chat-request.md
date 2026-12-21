# Record attached resources on the chat request

- **Status**: Done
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

**Starts**: as step 3 on the T-24t2b2p branch, after the handler change
(T-1zgv8kj).
It does not wait for `format` entries (RFD 144) because no `format` entry is
written.

**Not at the same time as** RFD 105 phases 1 and 2: all three rewrite
`ThreadParts` and the request building of the eight providers.
This one goes first.

Attached resources are recorded once, on the `ChatRequest` of the turn that
attached them, and each provider renders them in that request's message.
The first user message of a conversation then stops changing between
invocations.

A declaration is resolved only when no recorded resource names it.
Each recorded resource names the declarations it was resolved for, by their
canonical URLs (`Handler::canonical`), in `_meta` under
`computer.jp/attachments`.

- [x] Add `resources` to `ChatRequest`, and read and write both stored forms of
      `content`
- [x] Add fixtures of requests as stored today, loaded and written back byte for
      byte
- [x] Write the declarations a resource was resolved for on its block; two
      declarations that resolve to one resource in the same invocation give one
      snapshot that names both
- [x] Resolve a declaration only when no recorded resource names it or
      `--attach` names it
- [x] Render each request's resources in its own message in all eight providers,
      ahead of the request's text, with the forms each provider uses for
      attachments today, and remove `attachments` from `Thread` and
      `ThreadParts`
- [x] Read the inquiry backend's resources from its stream
- [x] Test a glob pattern (resolved once; a file that matches later is not
      attached), a Bear search (not run again), and a declaration that resolves
      to nothing (resolved again)
- [x] Test a conversation continued from a second checkout of the workspace: it
      reads no file

Done when a conversation with a `cmd://date` attachment, continued on a later
day, sends a first user message identical to the one it sent on the first day.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T20:33:24Z

The "Bear search (not run again)" item is tested with a search handler
registered in the test binary (`Lookup` in `cmd/query/attachments_tests.rs`),
which counts how often each search runs.
`a_recorded_search_is_not_run_again` asserts one run across two turns, and
`a_search_that_found_nothing_is_run_again` asserts two.
Neither depends on the Bear handler.
