# Enforce resolved tool argument constraints before every dispatch

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-08-21
- **Label**: domain=llm
- **Label**: package=jp_llm
- **Label**: type=bug

Tool-call validation checks missing and unknown names, but does not enforce
parameter types, enums, array item schemas, or nested value constraints.
It runs only for local tools; MCP and built-in tools bypass it.

The recorded provider fixtures already contain invalid calls that pass through
the test harness, including Cerebras arrays with numeric items, Google values
outside the declared enum, and llama.cpp JSON-looking strings where an array was
intended.

`conversation.tools.<name>.parameters` documents enums as allowed-value
constraints and supports forcing a value.
Those constraints must be enforced by JP rather than treated only as model
guidance.

Open PR #998 validates resolved schema definitions but does not validate
argument instances at dispatch time.

Acceptance criteria:

- Validate required fields, unknown fields, JSON types, complete-value enums,
  `items`, and nested `properties` against the resolved tool schema.
- Apply the same validation before local, MCP, and built-in dispatch.
- Normalize strict-provider `null` placeholders back to omission or the
  configured default before validation.
  Optional nullable values must not leak into a tool whose source schema does
  not accept `null`.
- Return the existing invalid-arguments tool response without invoking the
  target.
- Add tests using invalid calls taken from the Cerebras, Google, and llama.cpp
  fixtures.
- Add tests proving MCP and built-in parameter overrides are enforced.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-11T09:24:02Z

Implemented the strict-provider omission-decoding portion in the working tree:
request-local plans are produced by schema conversion, attached to transient
tool-call starts, and consumed by EventBuilder before constructing
ToolCallRequest.
OpenAI (streaming and non-streaming), OpenRouter, and llama.cpp are wired.
Source-nullable values and required properties are preserved; no generic null
repair or MCP default injection was added.

Reference and general composition decoding remains explicitly deferred to
T-0h28vbn.
Shared dispatch validation and default-policy work in this ticket remain open.

The new decoding tests were observed failing before the fix and pass after it.
Existing strict-schema, event-builder, and CLI turn-loop tests pass.

-----

- **From**: jp
- **Date**: 2026-09-25T08:02:25Z

Recording one consequence of where decoding lands, raised in review of PR #1164.

Decoding runs in `EventBuilder::handle_flush`, before the `ToolCallRequest` is
constructed, so the decoded arguments are what gets persisted and what goes back
on the wire on the next turn (`openai.rs` re-serializes `request.arguments`
verbatim into `types::FunctionCall`).
On turn N+1 the assistant history therefore carries `{"query":"parse_document"}`
for a tool whose outgoing strict schema lists `kinds` in `required`.

This is not a new precedent: `handle_flush` already replaces unparseable
argument JSON with an empty map before persistence, so persisted arguments have
never been byte-identical to what the model emitted.

Not verified empirically against provider-side replay validation.
The expectation is that OpenAI, OpenRouter, and llama.cpp validate on generation
rather than on replay.
If one of them did validate history, the failure is a 400 on the next request
rather than silent corruption.

The alternative shape (persist what the model emitted, decode on the way into
the executor) was weighed and rejected: anything reading arguments off the
stream rather than off the dispatch path would still see `kinds: null`, which is
the case this work exists to fix.

-----

- **From**: jp
- **Date**: 2026-12-16T15:08:27Z

Fixed in the schema-unification branch.

- **Full validation.** `jp_tool::violation::violations` checks a value against
  its whole schema with the `boon` crate, whose loader is replaced so a `$ref`
  never reaches the network or the disk.
  `format` stays an annotation for every draft, as in JSON Schema 2020-12.
  A schema that can't be compiled (an invalid one, or a `$ref` into another
  document) is skipped with a warning.
- **Every source.** `jp_mcp`'s `validate_arguments` runs it after coercion,
  defaults, and the existing missing/unknown check, and before `execute`
  dispatches to a local, MCP, or built-in tool.
  A fanned-out call validates each operation.
- **All failures at once.** `ServiceError::InvalidArguments(Violations)`
  replaces `InvalidArgument { path }`.
  The `invalid_params` message the model reads lists every failing place with
  its JSON pointer and reason.
- **Null placeholders.** These are removed before validation, by decoding
  (T-0h28vbn) and by coercion's existing "`null` on an optional field means
  omitted".
- **Tests.** `recorded_invalid_provider_calls_are_rejected` replays the invalid
  calls Cerebras, Google, and llama.cpp made in the `run_me` fixtures.
  `a_configured_parameter_override_is_enforced` shows that an `items.enum`
  override applied by `with_overrides` rejects a value at dispatch.

Structured responses get the same check in `turn_structured_data`, which returns
`StructuredDataError::Invalid` naming every violation.
