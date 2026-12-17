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

This work is done when every crate enforces the lints below, and every thread
and task JP starts reports a panic instead of stopping silently.

## Assertions

- [ ] Add `always-assert` (with its `tracing` feature) to the workspace
      dependencies.
- [ ] Describe `never!`/`always!` and the marker rule in the Development wiki
      (W-0e0va0y), next to the test layout page.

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

## Recovery

- [ ] Confirm native release profiles keep `panic = "unwind"` (only
      `wasm-release` sets `abort`).
- [ ] Add a panic hook that restores terminal state (cursor, status-region rows)
      before printing the panic message.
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
- [ ] Audit Tokio `spawn` sites for a discarded `JoinError`.

[RFD 153]: ../rfd/153-production-code-does-not-panic.md
