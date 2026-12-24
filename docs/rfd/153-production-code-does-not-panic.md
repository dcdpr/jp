# RFD 153: Production Code Does Not Panic

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-17
- **Summary**: JP code panics only where continuing would corrupt state;
  elsewhere types, errors, and recoverable assertions handle failure.

## Summary

JP's production code does not panic on reachable inputs or states.
Where possible, types make invalid states unrepresentable.
When a caller can handle a failure, the function returns a typed error.
Recoverable assertions check runtime invariants that types cannot express: they
panic in debug builds and fall back in release builds.
Production code panics only where continuing would corrupt state, and every such
site carries an explicit marker.

## Context

A panic in `jp` costs the user more than the operation that failed:

- **On the main thread**, the process exits mid-operation.
  Buffered output is lost, and terminal changes such as a hidden cursor or a
  status row are left behind.
- **On a worker thread**, the process keeps running but that thread's work
  stops.
  Callers waiting on the thread see a closed channel or block indefinitely, and
  unless the panic is handled, the failure is silent: output stops appearing, or
  a background task never finishes, with no error reported.

JP takes input from sources it does not control: model output, tool results,
config files, repository files, and command-line arguments.
A panic on any of these inputs is a user-visible bug, and most such bugs have a
valid response short of stopping the process.

Not every panic is explicit.
Rust code panics in more ways than `.unwrap()`, `.expect()`, and `panic!`:

- indexing and slicing (`v[i]`, `&s[a..b]`, including a `str` slice not on a
  UTF-8 character boundary);
- integer overflow, which panics in debug builds and wraps in release;
- `Instant` and `Duration` arithmetic, which panics on overflow in both debug
  and release builds;
- division by zero and `RefCell` borrow conflicts;
- standard library calls that panic on invalid arguments, such as `Vec::remove`,
  `Vec::split_off`, `Duration::from_secs_f64`, and `thread::spawn`.

These are ordinary operations, and their operands often come from the inputs
above: an index taken from model output, a duration read from a config file.
Banning explicit panic calls leaves all of these implicit paths open.
Avoiding panics requires deciding what happens when each fallible operation
fails: whether the failure can be ruled out at compile time, returned as an
error, recovered from, or whether panicking is the only safe response.

The rules below draw on how other Rust projects answer that question:

- **[rust-analyzer]** has to "handle any user input without panics".
  It recovers from impossible conditions with the `never!` and `always!` macros
  from [`always-assert`], which panic in debug builds and, in release, log the
  violation and return the boolean result so the caller can fall back.
  It also wraps each LSP request in `catch_unwind`.
- **[Oxide][omicron-10118]** historically advised panicking on every programmer
  error, and has since found many cases where the failure's effect is understood
  and bounded, so panicking is the worse choice.
- **[Andrew Gallant][burntsushi]** argues that a correct program never panics,
  and that `unwrap()` on an internal invariant is still fine: a correct program
  never triggers it, and when a bug does, the panic points straight at the
  cause.
  He also warns that a blanket lint invites `expect("no panic")`.
- **[TigerBeetle]** keeps assertions enabled in production: for a database,
  continuing past a broken invariant corrupts state, which is worse than a
  crash.
- The **[Cloudflare]** outage on 2025-11-18 came from an `unwrap()` on a limit
  exceeded by a generated config file, turning a recoverable failure into a
  crash.

These positions are compatible.
Encode invariants in the type system where possible, check the rest at runtime,
and decide between panicking and continuing based on whether continuing could
corrupt state.
For most of JP, a broken invariant affects one feature in one session, and
continuing is the better outcome.
For the conversation store, continuing with invalid state can write corrupt data
to disk, so panicking is the right choice.

## Decision

### Scope

The rules cover all of JP's code: the `jp` binary and its crates, the command
plugins, the development tools in `crates/internal/` and `.config/jp/tools/`,
and build scripts.
They do not cover tests and test support modules, where a panic is how a test
reports failure.

### Rules

In order of preference:

#### 1. Make the invalid state unrepresentable

Encode invariants in the type system so invalid code does not compile:

- **Validated types.** A newtype whose only constructor validates its input, so
  every value of the type is valid.
  Parse input into validated types where it enters the program, and pass the
  validated type instead of the raw value.
- **Typestates.** A type that represents a specific state so an operation can
  only be called in that state: a handle obtainable only while a lock is held,
  or a builder whose `build` method is available only after every required field
  is set.
- **Total operations.** Match exhaustively, use `.get()` instead of indexing,
  and use `checked_*` or `saturating_*` arithmetic on values that come from
  input or the clock.
  Use wrapping arithmetic only where wrapping is the intended result.

#### 2. Return an error

Use `?` to propagate failures that the caller can act on into the crate's typed
error.

#### 3. Assert recoverably

Check runtime invariants that the type system cannot enforce with `never!` or
`always!` from [`always-assert`] (with its `tracing` feature enabled).
In debug builds and tests, a violation panics.
In release builds, it logs at `error` level and the caller runs the fallback
branch:

```rust
if never!(start > end, "window range inverted: {start}..{end}") {
    return Vec::new();
}
```

#### 4. Panic only where continuing would corrupt state

When refusing the operation leaves stored state sound, return an error instead
(rule 2).
Panic only when the violation leaves shared in-memory state invalid, so
continuing could persist corrupt data.
Use `.expect("…")`, `panic!`, or `assert!`, and document the invariant in a `#
Panics` section on the function.
Never use `.unwrap()` outside tests.

Calls into dependencies follow the same rules: before calling a dependency
function, validate any input that its documentation says can panic.

### Markers

Every exception to the rules carries a marker with a reason: `qual:allow(…)
reason: "…"` for a [rustqual rule][rustqual], and `#[expect(clippy::…, reason
= "…")]` for a Clippy lint.
A marker is approved in review with the change that adds it.
Markers also form an inventory of remaining exceptions: each one identifies a
site where a future refactor can encode the invariant in the type system and
remove the marker.

### Recovery

A panic that gets past these rules is contained where it lands.
Containing a panic turns it into an error the user can read and releases
resources held by the failed operation, such as locks.
It does not resume the failed operation: any code sharing state with the
panicking task treats that state as invalid and does not persist it.

- **Threads.** Every thread JP spawns wraps its body in `catch_unwind`, logs any
  panic, and reports it to the user instead of stopping silently.
- **Tasks.** Every task JP spawns has an owner that detects when the task ends,
  even when its handle is not awaited.
  A panic reaches the owner as a failure, not as an event that never arrives.
- **Terminal.** A panic hook restores terminal state (cursor, region rows)
  before printing the panic message.
  The hook is best-effort and must not acquire a JP lock or wait on another
  thread, because the panicking thread may hold that lock or be that thread.
- **Build profile.** Native release builds keep `panic = "unwind"`, since
  `catch_unwind` does not catch panics under `panic = "abort"`.
  The browser bundles' `wasm-release` profile keeps `abort`.

### Enforcement

[`A20`][A20], the `rustqual` rule against `.unwrap()`, `.expect()`, `panic!`,
`unreachable!`, and `todo!`, stays unchanged.
The Clippy lints covering most of the remaining panic paths are enabled crate by
crate, following the rollout in [T-1haqqbv]: `indexing_slicing`, `string_slice`,
`arithmetic_side_effects`, `unchecked_time_subtraction`, `panic_in_result_fn`,
and `missing_panics_doc`.
Tests are exempted through `.clippy.toml` where Clippy supports it (such as
`allow-indexing-slicing-in-tests`).
Panic paths not covered by an existing lint are caught in code review until
custom lints cover them.
[T-247az2y] tracks applying this decision to existing code, including the lint
rollout and panic recovery for threads and tasks.

## Consequences

- Invalid input produces an error message instead of a crash, and a failing
  worker is reported instead of failing silently.
- Code that indexes, slices, or does arithmetic becomes more verbose, using
  `.get()`, `checked_*`, and explicit `None` handling.
  `arithmetic_side_effects` in particular flags plain counters, which may need
  markers.
- In release builds, a broken invariant under rule 3 produces a degraded but
  contained result instead of a crash, and logs an `error`.
  Debug builds and tests still panic on the violation.
- The only remaining panics are those allowed under rule 4, each documented in a
  `# Panics` section and marked.
  Requiring a reason on every marker addresses the `expect("no panic")` concern
  because reviewers see and approve the justification with the change.
- `always-assert` becomes a dependency.
  It is a single `no_std` file defining the `always!` and `never!` macros.
  With its `tracing` feature enabled, its only dependency is `tracing`, which JP
  already uses.

## References

- [rustqual]: the `rustqual` rules and how JP configures them.
- [T-247az2y]: applying this decision to existing code.
- [T-1haqqbv]: crate-by-crate rollout of the strict Clippy lint set.
- [PR #1460]: the review that prompted this decision.
- [rust-analyzer]: architecture, error handling.
- [`always-assert`]: the `never!` and `always!` macros.
- [omicron-10118]: Oxide on reporting impossible situations without panicking.
- [burntsushi]: Andrew Gallant, "Using unwrap() in Rust is Okay".
- [TigerBeetle]: TIGER_STYLE, assertions.
- [Cloudflare]: post-mortem of the 2025-11-18 outage.

[A20]: ../wiki/0s0f1jt-rustqual-rules.md#complexity
[Cloudflare]: https://blog.cloudflare.com/18-november-2025-outage/
[PR #1460]: https://github.com/dcdpr/jp/pull/1460
[T-1haqqbv]: ../ticket/1haqqbv-roll-out-the-strict-clippy-lint-set-to-every-crate.md
[T-247az2y]: ../ticket/247az2y-apply-rfd-153-s-no-panic-rules-to-existing-code.md
[TigerBeetle]: https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/TIGER_STYLE.md
[`always-assert`]: https://docs.rs/always-assert
[burntsushi]: https://burntsushi.net/unwrap/
[omicron-10118]: https://github.com/oxidecomputer/omicron/issues/10118
[rust-analyzer]: https://rust-analyzer.github.io/book/contributing/architecture.html#error-handling
[rustqual]: ../wiki/0s0f1jt-rustqual-rules.md
