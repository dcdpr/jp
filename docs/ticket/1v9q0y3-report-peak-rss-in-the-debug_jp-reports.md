# Report peak RSS in the debug_jp reports

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=tooling
- **Label**: type=enhancement

None of the three `debug_jp_*` reports says how much memory the run used.
`debug_jp_profile_heap` reports bytes requested through the Rust global
allocator, per call site, and only in a `dhat` build.
`debug_jp_trace` and `debug_jp_profile_sampling` report nothing about memory.

The peak resident set size (RSS) of the launched `jp` process answers "how much
memory did this command use" for all three reports.
It needs no instrumented build, and it includes memory allocated outside the
Rust global allocator.

## Approach

`LaunchResult` (`.config/jp/tools/src/debug_jp/util/launch.rs`) gains `peak_rss:
Option<u64>`, in bytes, and each report's Run section shows it below the
wall-clock duration.

- **Reap with `wait4`.** `wait_until` polls `Child::try_wait`, which returns no
  resource usage.
  On Unix, poll `libc::wait4(pid, &mut status, WNOHANG, &mut rusage)` and build
  the `ExitStatus` with `ExitStatusExt::from_raw`.
  `Handle::wait` must not call `Child::wait` afterward: once `wait4` has reaped
  the child, `Child::wait` fails with `ECHILD`.
  Every path reaps exactly once through `wait4`.
  When the last poll after the force-kill times out (a `jp` process still alive
  `reap_grace` after `SIGKILL`, such as one blocked in uninterruptible I/O),
  block in `wait4(pid, &mut status, 0, &mut rusage)`.
  This matches the blocking wait that `Child::wait` currently performs on this
  path and captures both the exit status and peak RSS.
- **Do not use `getrusage(RUSAGE_CHILDREN)`.** That avoids changing the reap
  path, but it reports the highest peak RSS across all waited-for children of
  the tool process, including `cargo build` and `git` run before `jp`.
- **Normalize the unit.** `ru_maxrss` is bytes on macOS and kilobytes on Linux.
- **Report `None` on Windows.** Reports omit the peak RSS line when `peak_rss`
  is `None`.
- **Document what the figure covers.** On Linux, a reaped child's `ru_maxrss` is
  the maximum of its own peak RSS and the peak RSS of any waited-for descendant,
  so an MCP server with higher peak memory than `jp` will dominate the figure.
  macOS behavior needs verification.

The three `write_run_stats` functions (`profile_heap_render.rs`,
`profile_sampling_render.rs`, `trace_render.rs`) are near-copies.
Merging them is not part of this ticket.

- [ ] Populate `LaunchResult::peak_rss` on Unix from the reaped child's rusage,
      in bytes
- [ ] Keep the shutdown ladder's behavior and its tests unchanged, including the
      blocking reap after a force-kill when the final poll times out
- [ ] Show peak RSS in the Run section of the heap, sampling, and trace reports
- [ ] Verify on macOS whether `ru_maxrss` includes waited-for descendants, and
      label the report line accordingly
- [ ] Test that a launched process reports a non-zero peak RSS
