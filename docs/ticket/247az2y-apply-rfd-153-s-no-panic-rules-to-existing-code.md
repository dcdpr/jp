# Apply RFD 153's no-panic rules to existing code

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=tooling
- **Label**: relevant-rfd=153
- **Label**: type=task

[RFD 153] decides that JP's code panics only where continuing would corrupt
state.
Everything else is handled through the types, a typed error, or a recoverable
`never!`/`always!` assertion.
The rules cover all code except tests.

This work is done when every crate enforces the lints below and every thread or
task that JP spawns reports panics instead of stopping silently.

## Assertions

- [ ] Add `always-assert` (with its `tracing` feature) to the workspace
      dependencies.
- [ ] Describe `never!`/`always!` and the marker rule in the Development wiki
      (W-0e0va0y), next to the test layout page.
- [ ] Decide how fallback branches are tested.
      `never!` and `always!` panic whenever debug assertions are on, which JP's
      `test` and `nextest` profiles inherit, so a normal test run never reaches
      a fallback.
      Options: a test job built with `-C debug-assertions=off`, or fallbacks
      factored so a test can call them directly.
      JP does not enable the crate's `force` feature.

## Lints

Roll out crate by crate, as T-1haqqbv does for the strict lint set:

- [ ] Set `allow-indexing-slicing-in-tests`, `allow-unwrap-in-tests`,
      `allow-expect-in-tests`, and `allow-panic-in-tests` in `.clippy.toml`.

- [ ] `indexing_slicing`

- [ ] `string_slice`

- [ ] `unchecked_time_subtraction`

- [ ] `panic_in_result_fn`

- [ ] `missing_panics_doc`

- [ ] `arithmetic_side_effects` (expect many findings on plain counters; decide
      per crate whether to use `arithmetic-side-effects-allowed` or markers)

- [ ] Set `check-private-items = true` in `.clippy.toml`, so
      `missing_panics_doc` covers private functions too.

- [ ] Cover the panic paths that no Clippy lint checks:

  - `assert!` and `assert_eq!` outside a function returning `Result`, which
        neither `A20` nor `panic_in_result_fn` flags;
  - standard library calls that panic on a bad argument (`Vec::remove`,
        `Vec::split_off`, `Duration::from_secs_f64`), possibly through
        `disallowed-methods`;
  - `RefCell` borrow conflicts.

  Decide per path between `disallowed-methods`, a `rustqual`
      `[[architecture.pattern]]` rule (not yet checked against macro calls), or
      a custom lint.

## Recovery

- [ ] Confirm native release profiles keep `panic = "unwind"` (only
      `wasm-release` sets `abort`).
- [ ] Add a panic hook that restores terminal state (cursor, status-region rows)
      before printing the panic message.
      It writes escape sequences straight to the terminal: no JP lock, and no
      call that waits on the printer worker, such as `Printer::suspend_regions`,
      which blocks until the worker acknowledges and deadlocks when the worker
      is the thread that panicked.
- [ ] Catch and report panics in the threads JP spawns:
  - `crates/jp_printer/src/printer.rs` (the printer worker; a panic here
        drops all later output silently)
  - `crates/jp_cli/src/cmd/plugin/dispatch.rs` (five sites)
  - `crates/jp_cli/src/cmd/plugin/process_tree.rs`
  - `crates/jp_cli/src/cmd/query/tool/coordinator.rs`
  - `crates/jp_cli/src/terminal_colors.rs`
  - `crates/jp_inquire/src/inline_reply.rs`
  - `crates/jp_plugin/src/client.rs`
  - `crates/jp_process/src/system.rs` (two sites)
  - `crates/jp_pty/src/terminal.rs`
  - `crates/plugins/command/review/src/browser.rs`
  - `crates/plugins/command/serve-chat/src/signal.rs` (two sites)
  - `crates/plugins/command/vite/src/serve.rs` (two sites)
  - `crates/internal/dash/src/main.rs`, `source.rs`,
        `source/github/label.rs`, `source/github/merge.rs`
- [ ] Audit Tokio `spawn` sites for a discarded `JoinError`, including tasks
      whose handle is dropped.
      `ToolCoordinator::spawn_step` in
      `crates/jp_cli/src/cmd/query/tool/coordinator.rs` drops its handle: if the
      executor panics, `ToolEvent::Step` never arrives and the call waits until
      cancelled.
      Test that a panicking executor settles the call.

[RFD 153]: ../rfd/153-production-code-does-not-panic.md
