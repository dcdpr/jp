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

The peak resident set size of the launched `jp` answers "how much did this
command use" for all three.
It needs no instrumented build, and it includes memory allocated outside the
Rust global allocator.

## Approach

`LaunchResult` (`.config/jp/tools/src/debug_jp/util/launch.rs`) gains `peak_rss:
Option<u64>`, in bytes, and each report's Run section shows it below the wall
clock.

- **Reap with `wait4`.** `wait_until` polls `Child::try_wait`, which returns no
  resource usage.
  On Unix, poll `libc::wait4(pid, &mut status, WNOHANG, &mut rusage)` and build
  the `ExitStatus` with `ExitStatusExt::from_raw`.
  `Handle::wait` then stops calling `Child::wait`: once `wait4` has reaped the
  child, std's wait fails with `ECHILD`.
- **Not `getrusage(RUSAGE_CHILDREN)`.** It leaves the reap path alone, but
  reports the largest child the tool process has waited for, and that process
  runs `cargo build` and `git` before it launches `jp`.
- **Normalise the unit.** `ru_maxrss` is bytes on macOS and kilobytes on Linux.
- **Windows reports `None`.** A report leaves the line out when the value is
  absent.
- **Say what the figure covers.** On Linux a reaped child's `ru_maxrss` is the
  larger of its own peak and that of the largest descendant it waited for, so an
  MCP server heavier than `jp` owns the number. macOS is expected to match and
  is not verified.

The three `write_run_stats` functions (`profile_heap_render.rs`,
`profile_sampling_render.rs`, `trace_render.rs`) are near-copies.
Merging them is not part of this ticket.

- [ ] Populate `LaunchResult::peak_rss` on Unix from the reaped child's rusage,
      in bytes
- [ ] Keep the shutdown ladder's behaviour and its tests unchanged
- [ ] Show the figure in the Run section of the heap, sampling, and trace
      reports
- [ ] Check on macOS whether the figure includes descendants, and word the
      report line to match
- [ ] Test that a launched process reports a non-zero peak
