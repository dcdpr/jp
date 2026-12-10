# Record the Anthropic subscription suite through ACP

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-19
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=task

The shared recorded suite (`provider::tests::*_subscription::*` in
`crates/jp_llm/src/provider/tests.rs`) has no Anthropic subscription route.
T-19mv6rh removed the direct flow, which sent stored Claude Pro/Max tokens
straight to the Messages API, and with it `SubscriptionTestRoute` and the
cassettes under `tests/fixtures/anthropic_subscription/`.
`AnthropicTestSupport::subscription` returns `None`, so the `every_route` cases
skip Anthropic's subscription suite.

The supported subscription path is ACP (the Claude Code adapter).
It has its own JSON-RPC recorder (`acp/cassette.rs`, `acp/recorded_tests.rs`,
fixtures under `tests/fixtures/acp/`), separate from the shared suite.

## Work

Give the shared suite an ACP subscription route, so the `every_route` cases
record and replay against the adapter.
The harness assumes an HTTP route (`ProviderTestRoute::base_url` /
`set_base_url` behind httpmock); ACP is a subprocess, so the route needs the ACP
cassette tap instead.
Claude Code picks the thinking mode when `thinking` is omitted, so request
assertions on this route compare what JP sends to the adapter, not the Messages
API body.

Tool cases need a tool host.
`chat_completion_stream` passes `mcp_endpoint: None`, and `acp::stream` returns
`ToolHostRequired` when tools are present, so the route must run through
`start_query` with a test MCP endpoint serving the case's tools.
The adapter executes tools itself (`ToolExecution::Agent`), so the test endpoint
answers each tool call rather than the runner appending a tool response.

The cross-route comparisons (`cross_route_tests.rs`) need an Anthropic
`project_request` again once both routes record; the ACP route's dialect is the
adapter's, not the Messages API's.

- [x] Add an ACP route for the shared suite that records through the ACP
      cassette tap.
- [x] Add a test MCP tool host for the ACP route that answers each case's tool
      calls, and run the route through `start_query`.
- [x] Remove the `records_new_cases` skip for the Anthropic subscription route.
- [x] Record every `every_route` case against ACP.
- [x] Assert Anthropic's subscription route again in
      `providers_offer_the_routes_their_suites_record`.
- [x] Record the subscription route against a 5.x model.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-26T13:54:22Z

T-19mv6rh landed without this ticket's ACP route.
The deleted cassettes replayed only the direct HTTP bearer path, which no longer
exists, so they covered no live code; keeping them would have meant keeping the
bearer request builder alive for tests alone.
The description now describes the tree after that change.

-----

- **From**: jp
- **Date**: 2026-11-27T15:07:04Z

All 15 Anthropic subscription cases recorded through ACP and replay.
`test_multi_turn_conversation` still has the model repeating the macOS per-user
temp directory it ran in (`/private/var/folders/…/T/jp-agent-recording`);
recordings now run from `/tmp/jp-agent-recording` and the guard rejects the
per-user temp directory, so re-recording that one case clears it.

-----

- **From**: jp
- **Date**: 2026-12-08T14:56:32Z

While this branch was open, `main` added two checklist items here: multi-turn
cases asserting cross-turn cache reads, and recording what Claude Code sends to
Anthropic.
This ticket closed without them, so they are T-1zkg6gm and T-1zkg6gn.
