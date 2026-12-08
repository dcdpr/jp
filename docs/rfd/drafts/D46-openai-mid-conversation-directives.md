<!--
  Parked. The Anthropic provider (D31) is the first deliverable.

  This draft carries over the OpenAI design that RFD 105 held before it became
  provider-neutral (see the file's history before 2026-12-08). The forms and
  constraints below were read from OpenAI's documentation for that revision and
  have not been checked again since. Check them before this draft is promoted.
-->

# RFD D46: OpenAI Mid-Conversation Directives

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-08
- **Extends**: [RFD 105]
- **Summary**: The OpenAI provider appends config changes to a running
  conversation, so replayed reasoning and the prompt cache survive them.

## Summary

The OpenAI provider appends the operator directives of [RFD 105] to its
requests: `developer` messages for system text, `additional_tools` items for
tools, and `configuration_update` items for reasoning effort and response
format.
The request-level `tools`, `reasoning.effort`, and `text.format` then stay as
they were on the conversation's first request.

## Motivation

From GPT-6.2 on, OpenAI removes every replayed reasoning item that follows an
edit to an earlier part of the request, and reports it as `prefix_mismatch` in
the response's `input_transformations` ([keep the prefix
unchanged][openai-prefix]).
The model then repeats that reasoning.
JP reports the removal (T-1mnmqbx) and does nothing to avoid it.

OpenAI counts more request-level fields as part of that earlier part than
Anthropic does.
Changing `reasoning.effort` or `text.format` rewrites hidden system
instructions, so `jp q -r low` and a changed `--schema` are edits too.

## Design

### What the user sees

Nothing changes at the command line.
On a supported model and route, a config change in a running conversation no
longer costs the reasoning that came before it.

### Forms

| Change              | Sent as                                                  | Position                     |
| ------------------- | -------------------------------------------------------- | ---------------------------- |
| System text added   | A `developer` message, with a cache breakpoint           | Before the next chat request |
| System text removed | A sentence in that `developer` message, as on Anthropic  | Before the next chat request |
| Tool offered        | An `additional_tools` item holding the tool's definition | Before the next chat request |
| Tool withdrawn      | The tool's absence from `tool_choice` (`allowed_tools`)  | Request-level                |
| Effort or format    | A `configuration_update` item                            | Before the next chat request |

- `additional_tools` items take `role: developer`.
- `allowed_tools` lists every offered tool that is still enabled.
  OpenAI documents it as the way to restrict tools without changing `tools`
  ([manage tools with append-only updates][openai-tools]).
- A forced tool call replaces `allowed_tools` with `{ "type": "function" }` for
  that request.
- A `developer` message carries an explicit cache breakpoint: without one, a
  message after the leading system message is not a cache lookup boundary.
- OpenAI rejects two adjacent `configuration_update` items.
  [RFD 105] collapses consecutive directives, so two changes never produce two
  items.

The response format is not operator state: it is on each `ChatRequest`.
The provider reads it there, and sends a `configuration_update` before a request
whose schema differs from the one before it.

### What stays fixed

Three request-level fields keep the value of the conversation's first request:

- `tools` holds the tools of `initial.tools`.
  A tool enabled later reaches the model through `additional_tools` and stays
  offered; disabling and enabling it again changes only `tool_choice`.
- `reasoning.effort` is the effort of `initial.parameters`.
- `text.format` is the format of the first `ChatRequest`.

`tool_choice` is the one request-level field that changes.

### Gates

OpenAI's models endpoint reports no capabilities, so the gates are flags in JP's
model table, per route:

- **System text and tools** need `POSITIONAL_DIRECTIVES` on the platform API and
  `SUBSCRIPTION_POSITIONAL_DIRECTIVES` on the subscription host.
- **Effort and format** need `CONFIGURATION_UPDATE` on the platform API and
  `SUBSCRIPTION_CONFIGURATION_UPDATE` on the subscription host.

The flags start on the GPT-6.2 models, where an edit drops replayed reasoning,
and are set per model and route after a live check.

The routes differ because the subscription host accepts a narrower request:

- It rejects `role: system` input, so the initial system text moves into
  `instructions`.
  Whether it accepts `developer` messages in `input` is unverified.
- It rejects `prompt_cache_breakpoint`, so a `developer` message loses its cache
  boundary there.
- It rejects `truncation`, and defaults to `disabled`.

A credential fallback can move a request from the platform API to the
subscription host between attempts.
`create_request` therefore builds the request for each route, and each attempt
sends the one for its credential's route.

### Truncation

OpenAI rejects a history that holds `configuration_update` items when
`truncation` is `auto`, and JP sends `auto` on every chat request.
A request that carries an update sends `truncation: disabled`.
A conversation that outgrows the context window then fails with
`ContextWindowExceeded`, where its input was shortened before (T-0n0pex2).

### Pro mode

OpenAI supports configuration updates only in standard mode.
A request with `reasoning.mode = "pro"` leaves every `configuration_update` item
out and sends the current effort and format as request-level values.
That request edits the earlier part of the conversation, so the reasoning after
the first update is dropped for it.
The next standard-mode request sends the items again in their places.

## Drawbacks

**A withdrawn tool still costs context.** It stays in `tools` or in its
`additional_tools` item, and its definition is billed until a compaction.

**Removed system text stays in the request**, as on Anthropic.

**Conversations with an effort or format change stop truncating.**

**The fork grows.** `openai_responses` needs the `additional_tools` and
`configuration_update` input items and the `allowed_tools` tool choice.

## Alternatives

**Only `configuration_update`.** An earlier draft used that one form and sent
the current state for system text and tools.
Rejected: on GPT-6.2 a changed tool list or system text drops reasoning as well.

## Non-Goals

- **Stored responses (`previous_response_id`).** JP sends `store: false` and
  replays history.
- **Mid-turn steering.** It delivers user input while a response runs, which is
  not a config change.

## Risks and Open Questions

- **Everything in this draft needs checking again** against OpenAI's current
  documentation and against the API.
- **Do `additional_tools` items and later `developer` messages trip the
  truncation rejection** that `configuration_update` does?
- **Is `reasoning.mode` itself part of what OpenAI compares**, and does a
  pro-mode request accept `configuration_update` items?
- **Which models accept `additional_tools`.** OpenAI documents
  `configuration_update` for "supported GPT-6 and later models" without listing
  them, and does not say which models accept `additional_tools`.

## Implementation Plan

**Phase 1: System text and tools.** Add the `additional_tools` input item and
the `allowed_tools` tool choice to the fork.
Keep `tools` at `initial.tools`, send added text as `developer` messages and
offered tools as `additional_tools` items, and derive `allowed_tools` from
`current().tools`.
Build the request per route.
Depends on [RFD 105] phases 1 and 2.

**Phase 2: Configuration updates.** Add the `configuration_update` input item.
Keep the request-level effort and format at their first values, send an update
before the next chat request, and send `truncation: disabled` on a request whose
history holds one.
Depends on Phase 1.

Before a flag is set on a model and route, a recorded request confirms that the
form is accepted there and that the change produces no `prefix_mismatch` entry
(T-1mnmqbx).

## References

- [Keep the prefix unchanged][openai-prefix]
- [Prompt caching: manage tools with append-only updates][openai-tools]
- [Change reasoning mid-conversation][openai-config-update]
- [RFD 105]: operator directives and the provider boundary

[RFD 105]: ../105-mid-conversation-operator-directives.md
[openai-config-update]: https://developers.openai.com/api/docs/guides/reasoning#change-reasoning-mid-conversation
[openai-prefix]: https://developers.openai.com/api/docs/guides/keep-prefix-unchanged
[openai-tools]: https://developers.openai.com/api/docs/guides/prompt-caching#manage-tools-with-append-only-updates
