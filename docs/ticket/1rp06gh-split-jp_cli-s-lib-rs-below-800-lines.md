# Split jp_cli's lib.rs below 800 lines

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-25
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=task

`crates/jp_cli/src/lib.rs` has 946 production lines, exceeding the 800-line
`[srp] file_length` limit in `.config/rustqual/config.toml`.
It carries a `qual:allow(srp, file_length=1000)` pin so the `qual` gate fails if
the file grows past 1,000 lines.

The file was over the limit before, but went uncounted: `mod env_testing;` near
the top was marked `#[cfg(test)]`, and rustqual stops counting at the first
`#[cfg(test)]` (T-1haqsmg).
Moving `EnvVarGuard` to `jp_test::env_var` (T-1dhs4hp) removed that line.

Split by responsibility into child modules:

- the run entry point and its outcome handling (`run`, `run_inner`,
  `RunOutcome`, trace-log persistence, `parse_error`);
- config resolution and loading (`resolve_config`, `Resolved`,
  `effective_cfg_overrides`, `load_base_partial`, `load_user_global_partial`,
  `load_partial_configs_from_files`, `KeyValueOrPath`, `CfgKeyword`);
- workspace loading and checkout registration (`load_workspace`, `LoadIntent`,
  `register_checkout`, `register_workspace_checkout`,
  `cleanup_workspace_session_records`);
- logging (`TracingGuard`, `TraceSink`, `configure_logging`, `JP_CRATES`);
- runtime and threads (`build_runtime`, `worker_threads`, `num_threads`,
  `drain_background_tasks`).

Remove the `file_length` pin once the file is under 800 production lines.
Move each function whole: `qual diff` keeps a moved item's findings at their
baseline only when the old file no longer defines it.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T19:58:29Z

`lib.rs` is below 800 production lines and the `file_length` pin is gone.
Three of the five groups moved, each whole:

- logging (`LogFormat`, `TracingGuard`, `TraceSink`, `configure_logging`,
  `logs_to_stderr`, `file_log_filter`, `JP_CRATES`, `REASONABLE_MORE`) to
  `logging.rs`, with its tests in `logging_tests.rs`;
- runtime and threads (`build_runtime`, `worker_threads`, `num_threads`) to
  `runtime.rs`, with the two public functions re-exported from the crate root as
  before;
- workspace loading and checkout registration (`load_workspace`, `LoadIntent`,
  `prepare_conversation_store`, `register_checkout`,
  `register_workspace_checkout`, `cleanup_workspace_session_records`) to
  `workspace_load.rs`.

The run entry point stays in `lib.rs`, where it belongs.
Config resolution and loading (`resolve_config`, `load_base_partial`,
`KeyValueOrPath`, ...) also stays for now; it is the next candidate if the file
grows again.
