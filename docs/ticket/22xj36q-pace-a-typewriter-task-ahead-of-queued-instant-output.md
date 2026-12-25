# Pace a typewriter task ahead of queued instant output

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-14
- **Label**: client=cli
- **Label**: package=jp_printer
- **Label**: type=enhancement

`style.typewriter.max_latency` bounds how long a typewriter task waits behind
earlier output before it starts typing (`jp_printer::pacing`, #1460).
An instant task gets no start deadline because `enqueue_burst` in
`crates/jp_printer/src/printer.rs` only records typewriter tasks in the pacing
queue.
So chrome printed instantly behind a long table or list, such as a tool call
header, waits out the full typing duration of the block (up to five times
`max_latency`, `1s` at the default) instead of `max_latency`.

Give instant tasks a queue entry with zero work, as zero-delay typewriter tasks
already have, so the block ahead of them speeds up to emit them within
`max_latency`.
First decide whether `max_latency` should cover instant output at all.
Its doc comment refers to output that "starts typing", and covering chrome means
a block types faster whenever a status line or tool header is queued behind it.

Raised in review of #1460:
<https://github.com/dcdpr/jp/pull/1460#discussion_r4905429501>.
