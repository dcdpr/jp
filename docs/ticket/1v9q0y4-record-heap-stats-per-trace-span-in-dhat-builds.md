# Record heap stats per trace span in dhat builds

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=tooling
- **Label**: package=jp_cli
- **Label**: type=enhancement

`debug_jp_profile_heap` reports which call sites allocate the most over a whole
run.
It does not say when: whether the heap grew during a turn, a tool execution, or
a conversation save.

[D32] adds spans for those phases (`cmd`, `query`, `turn`, `llm_stream`,
`tool_execution`, `conversation_persist`).
A `dhat` build can read the live and peak heap size at any point with
`dhat::HeapStats::get()`, so reading it at span boundaries gives a per-phase
view with no profiling code at any call site.

Blocked on [D32] Phase 2 (initial spans), which follows its Phase 1 and [D15]
Phase 1.
Both RFDs are drafts.

## Sketch

- A `tracing_subscriber` layer in `jp_cli`, compiled only with the `dhat`
  feature, reads `HeapStats::get()` when a span opens and when it closes.
- The layer writes its records to a file of its own next to the dhat JSON in
  `tmp/profiling/`: the span's name, its identifying fields (`number`, `tool`),
  live bytes at open and at close, and the process peak at close.
- `debug_jp_profile_heap` reads that file and adds a section to its report, one
  row per span.

The layer writes its own file because it has no clean way to put the values into
the trace log.
`tracing` fixes a span's field names when the span is created, so recording heap
fields on the span would put profiling fields in every span constructor.
A separate file also keeps the heap tool independent of the log file encoding,
which [D32] leaves open.

## Constraints

- `jp_trace` does not depend on `dhat`.
  `jp_trace::configure` has to accept an extra layer from `jp_cli`; raise it on
  [D32] if its design does not allow that.

- `HeapStats::get()` panics when no `Profiler` is running, so the layer must not
  see a span after the profiler in `jp_cli::run` is dropped.

- `max_bytes` is the peak since the profiler started.
  A span's own peak is known only when the span raises that peak; otherwise its
  row shows net growth, `curr_bytes` at close minus at open.

- [ ] `jp_trace::configure` accepts a layer supplied by `jp_cli`

- [ ] The layer records heap stats at span open and close in `dhat` builds

- [ ] `debug_jp_profile_heap` renders a per-span section

- [ ] No `cfg(feature = "dhat")` at span call sites

[D15]: ../rfd/drafts/D15-structured-logging-infrastructure.md
[D32]: ../rfd/drafts/D32-jp-tracing-infrastructure.md
