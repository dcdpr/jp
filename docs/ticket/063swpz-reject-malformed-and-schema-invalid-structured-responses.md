# Reject malformed and schema-invalid structured responses

- **Status**: Todo
- **Kind**: Bug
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
- **Date**: 2026-09-18T18:11:29Z

One consequence of this is fixed; the cause is not.

Following the title path down from `EventBuilder`, the response that carries no
structured title leaves `TitleGeneratorTask::title` as `None`, and `sync` then
wrote `m.title = None` — so a conversation that already had a title lost it.
Reachable by `jp c fork <id> --no-turns --title "Design notes"` followed by a
query, since the spawn guard in `query.rs` admits an existing conversation
through its `stream.is_empty()` arm.
A cancelled title task took the same route: `run` traces the cancellation and
still returns `Ok`, so the task is collected and synced like any other.

`sync` now returns early when the run produced no title (`fix(task): Keep a
conversation's title when generation produces none`, with tests in
`crates/jp_task/src/task/title_generator_tests.rs`).

That stops the damage and changes nothing about the diagnosis.
A provider returning plain text for a schema-bearing request is still wrapped in
`Value::String` and emitted as a successful `ChatResponse::Structured`, and
`jp_llm::title::generate` still documents an empty vec as the normal outcome
("callers decide whether that is an error").
The acceptance criteria about schema validation at the boundary and a typed
failure the retry layer can see are untouched, and the criterion about the title
task reporting the failure is only half-met: it warns, it no longer destroys,
and it still exits successfully.
