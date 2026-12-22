# Reject malformed and schema-invalid structured responses

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-08-21
- **Label**: domain=llm
- **Label**: package=jp_llm
- **Label**: type=bug

The Ollama structured-output cassette returns plain text despite receiving the
title JSON schema.
`EventBuilder` wraps the parse failure in `Value::String` and emits
`ChatResponse::Structured`, so the background title task treats it as structured
data, extracts no title, and returns success without updating the title.

Evidence:

- `crates/jp_llm/tests/fixtures/ollama/test_structured_output.yml`
- `crates/jp_llm/tests/fixtures/ollama/test_structured_output.snap`
- `crates/jp_llm/src/event_builder.rs`
- `crates/jp_task/src/task/title_generator.rs`

Acceptance criteria:

- Malformed JSON cannot be represented as a successful
  `ChatResponse::Structured`.
- Parsed JSON is checked against the schema attached to the request.
- A malformed or nonconforming response produces a typed failure that the retry
  layer or caller can handle.
- Background title generation reports the failure rather than silently
  succeeding without a title.
- Provider fixture tests assert schema conformance, including the existing
  Ollama cassette.
- Cover valid JSON with the wrong shape, wrong field types, and wrong array
  cardinality.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-22T22:29:12Z

Responses that are cut short belong to this ticket too.
When a response ends early (`FinishReason::MaxTokens`, or Anthropic's
`model_context_window_exceeded`, reported as `FinishReason::Other`), its partial
structured output is kept:

- `jp query` prints the partial JSON.
- `EventBuilder` stores it as a string when it does not parse.
- `event_builder::structured_data` ignores the finish reason, so title
  generation silently produces no title.

`jp query --schema` and tool inquiries already fail with an error when the
schema's root is an object.

The Anthropic schema gate added in PR #1519
(`crates/jp_llm/src/provider/anthropic/schema_gate.rs`) withholds structured
output from models later than Claude 5.5 until the response ends, but releases
it on an early finish.
Dropping it there would cover those requests only, so it was left for the
provider-independent fix here.

The typed failure can use `StreamErrorKind::UnusableResponse`, which the same PR
adds: the retry layer discards such a response and resends the request once.
A response cut short by a token limit would likely be cut short again, so that
case should set `retryable: false`.

Raised in review on PR #1519 (comment 5024350024).
