# Enforce JP conventions with clippy config and dylint

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-04
- **Label**: domain=tooling
- **Label**: type=pre-rfd

Several JP conventions are written down (contributor docs, assistant
instructions) but nothing checks them, so they are caught case by case in
review.
Some can be enforced with configuration clippy already reads; the rest need
project-specific lints, which `dylint` makes possible.

Neither overlaps with rustqual. rustqual measures structure (size, complexity,
duplication) from syntax alone; these are rules about what code may do and
where, and most of them need types.

## Step 1: clippy's `disallowed-*` lists

`.clippy.toml` has `disallowed-methods`, `disallowed-types` and
`disallowed-macros`, all empty.
A ban there applies to the whole workspace; the module that owns the banned
thing opts back in with an inner `#![expect(clippy::disallowed_methods, reason =
"…")]`.
Candidates:

- `std::io::stdout` and `std::io::stderr` outside `jp_printer` and binaries'
  `main`.
  `clippy::print_stdout` and `print_stderr` only see the macros.
  `jp_cli` writes to `io::stderr()` directly in `bootstrap.rs`, `cmd/target.rs`
  (4 sites) and `cmd/workspace/target.rs` (2), the bug class in T-0ffsv2r.
- The run-to-completion `std::process::Command` methods (`output`, `status`)
  outside `jp_process`, which is the `ProcessRunner` seam.
  `spawn` stays allowed: long-lived processes (MCP servers, ACP, plugins) are
  outside `jp_process`'s scope.
  Direct callers today include `jp_cli/src/lib.rs`, the ticket plugin and the
  gui plugin.
- `std::fs` in `jp_config` outside its `fs` and `util` modules.

Check `clippy::absolute_paths` (a restriction lint) for the "import, don't
qualify" rule before writing anything for it.

## Step 2: a dylint library

For rules clippy can't express.
`exodus_lints`, in another JP-managed workspace, is a working example: a
`cdylib` with one late lint pass and 17 rules.
Each diagnostic carries a note on why and a `help` naming the section of the
conventions document it enforces, and every rule has `dylint_testing` UI tests.
Candidates for JP:

- A `use` inside a function body, outside `#[cfg(...)]` code.
- An inline `#[cfg(test)] mod tests { … }` instead of a `#[path =
  "…_tests.rs"]` file.
- A conversion before `?` that `?` already does: `.ok_or_else(|| E::from(x))?`,
  `.map_err(Into::into)?`.
- Prose in a tracing field (exodus's `PROSE_IN_TRACE_FIELD`), once D15 and D32
  settle what a field may carry.

## Costs

- The lint crate builds on the workspace's own nightly, never a second one.
  `exodus_lints` pins `nightly-2026-10-01` and JP `nightly-2026-03-26`, so this
  depends on T-1dhs4hp moving JP forward.
  It adds `rustc-dev` to the toolchain's components.
- `clippy_utils` is released for one exact nightly, and rustc's internal API
  changes between nightlies.
  Every toolchain bump has to land on a nightly that has a `clippy_utils`
  release and port the lint crate to any rustc API changes.
- Requires a separate Cargo workspace (it cannot be a member of the root
  workspace) and a per-target `dylint-link` linker configuration.
  `exodus_lints` configures only `aarch64-apple-darwin`; CI runs Linux and
  Windows.
- Requires `cargo-dylint` and `dylint-link` in CI, plus an extra type-checking
  pass over the workspace (roughly the cost of the `lint` job).

Step 1 has none of these costs, so it goes first; it may cover enough that step
2 can wait.
Whether to adopt step 2, and with which rules, needs an RFD.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-13T20:46:49Z

Another step 2 candidate: a tracing macro whose message is not a plain string
literal, or that carries format arguments (`warn!("Failed: {e}")`).
It is the inverse of `PROSE_IN_TRACE_FIELD`: data in the message rather than
prose in a field.
T-1jgcgff converts the existing sites; this rule would keep them converted.

-----

- **From**: jp
- **Date**: 2026-11-29T19:13:34Z

Findings from porting T-1haqsmg's `test-layout` check to dylint, investigated on
PR #1407.

**It can be a lint.** After cfg-stripping, rustc leaves a structured `CfgTrace`
attribute on each node it keeps, and clippy's AST-level `ast_utils::is_cfg_test`
already reads it (`module_style` and `items_after_test_module` rely on it).
An early lint pass sees `cfg(test)` items, whether a module is inline or loaded
from a file (`ModKind::Loaded(_, Inline::Yes/No, _)`), item order, and spans
that map to files.
It needs only `rustc_ast`, `rustc_lint`, `rustc_span` and `rustc_session`, not
`clippy_utils`, which removes the exact-nightly coupling for this rule
(`clippy_utils` 0.1.102 targets `nightly-2026-11-12`; JP is on `2026-11-24`).

**What it would lose against `test-layout`.** `test-layout` parses every file
whatever the platform or features.
A lint sees only what the current compilation compiles, so `cfg(windows)` and
`cfg(target_os = "macos")` code is invisible to a Linux job, and feature-gated
code needs `--all-features`.
Test-only items exist only in the `--test` build and `cfg(not(test))` items only
in the normal one, so it needs `--all-targets`.
It costs a full workspace check under the dylint driver, roughly the clippy job,
against seconds for `test-layout`.

**Not yet verified:** whether `CfgTrace` lands on fields, variants, arms and
statements as well as items; whether `#[path]` survives module loading in the
AST; whether `dylint_linting` 6.4 builds on JP's nightly; whether
`dylint_testing` UI tests handle multi-file fixtures compiled with `--test`.

**From `exodus_lints`:** worth copying are the crate shape (`cdylib`, own
`[workspace]`, `rustc-dev`, `dylint-link`, `rustc_private` rust-analyzer
metadata), notes and help naming the convention, and `dylint_testing` UI tests.
Not worth copying: the linker set only for `aarch64-apple-darwin` (CI runs Linux
and Windows), one 1,260-line `lib.rs`, `#[test] fn ui()` inside `lib.rs`, and
`[unstable] build-dir-new-layout = false`, which probably works around nightly
cargo's build-dir change breaking dylint's artifact lookup.

**Plan agreed:** a spike on its own branch builds `crates/internal/lints` with
one early pass porting `test-layout`'s rules, plus UI tests; plants one breach
per rule (field, arm and statement included); confirms both checkers report the
same set; and times it.
Its numbers go into the RFD this ticket already calls for.
If the RFD adopts dylint, the lint replaces `test-layout`; if not, `test-layout`
stays and is reported from `cargo_check`.

Two clippy restriction lints cover parts of the rule, and both are now denied in
the workspace lints: `mod_module_files` and `tests_outside_test_module`.
The second has two gaps `test-layout` does not.
It fires on every `#[test]` in an integration test under `tests/`
([rust-clippy#11024], open since 2023), so the 26 such files carry an
`#![expect]` for it.
And its `is_cfg_test` matches only a bare `test`, so a module declared
`#[cfg(all(test, unix))]` reads as production; the 28 such declarations in
`.config/jp/tools` carry `#[cfg(test)]` and `#[cfg(unix)]` as two attributes
instead.

-----

- **From**: jp
- **Date**: 2026-12-11T21:22:22Z

Step 1 has its first entries: `.clippy.toml`'s `disallowed-types` lists
`inquire`'s six prompt widgets (`Confirm`, `CustomType`, `MultiSelect`,
`Password`, `Select`, `Text`), so a prompt is opened through `jp_inquire`.

It follows the shape described above.
`jp_inquire` opts back in with an inner `#![expect(clippy::disallowed_types)]`
in `lib.rs`.
The 19 uses in `jp_cli` that predate the list each carry an `#[expect]` naming
T-21aem2e, on the statement that constructs the widget and on the four `use`
items, so an expectation left behind once a site is moved fails the lint too.

One thing the list cannot do: it names types, so it would not see `inquire`'s
`prompt_*` one-liner functions.
Those sit behind the `one-liners` feature, which the workspace does not enable.

[rust-clippy#11024]: https://github.com/rust-lang/rust-clippy/issues/11024
