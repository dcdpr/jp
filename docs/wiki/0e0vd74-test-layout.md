# Test Layout

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-11-26
- **Parent**: W-0e0va0y
- **Label**: domain=tooling
- **Summary**: Where a Rust module's tests live, the one declaration that
  reaches them, and how test-only code moves out of production files.

Test code lives in test files.
A production file reaches its tests through one declaration, its last item, and
no other code in it depends on `cfg(test)`.

The layout keeps test code out of what production compiles and what rustqual
counts. rustqual stops counting a file's production lines at the first line
starting with `#[cfg(test)]`, so a test-only item partway down a file hides
everything below it from the `SRP-002` file-length limit.

## One test module

A module `foo.rs` with one test module ends with:

```rust
#[cfg(test)]
#[path = "foo_tests.rs"]
mod tests;
```

`foo_tests.rs` sits beside `foo.rs` and declares no modules of its own.

A module named after a keyword drops the underscore its file name needs:
`use_.rs` has `use_tests.rs`.

## Several test modules

A module with more than one test module ends with a bare declaration, which
loads `foo/tests.rs`:

```rust
#[cfg(test)]
mod tests;
```

`foo/tests.rs` declares every other test module of `foo`, each with a `#[path]`
naming a file beside it in `foo/`:

```rust
#[path = "other_tests.rs"]
mod other_tests;

#[path = "test_support.rs"]
pub(crate) mod test_support;

// The tests themselves may follow, or live only in `other_tests.rs`.
```

A test file may declare only other test files (`tests.rs`, `*_tests.rs`) and a
single `test_support.rs` module.
`test_support.rs` holds shared helpers, fixtures, and test doubles, and contains
no `#[test]` functions.
Using the fixed name `test_support.rs` allows tools that classify files by name,
such as rustqual's DRY pass (`.config/rustqual/dry.toml`), to recognize it as
test code.

Every `mod` in a test file carries a `#[path]`. rustc treats a file loaded
through a `#[path]` as owning its directory, and rustqual's resolver does not,
so an unpathed `mod` would resolve differently for the two.

A crate root, `lib.rs` or `main.rs`, owns its directory, so a bare `mod tests;`
there would load `src/tests.rs`.
It names its test directory instead: `#[path = "lib/tests.rs"]`.

Nesting a test module under `tests` changes its module path, and with it the
names of its `insta` snapshots.
Rename the snapshot files when moving one, and keep their contents.

## What counts as test-only

- A `cfg` requires `test` when it is `test`, an `all(…)` holding `test`, or an
  `any(…)` whose every branch requires `test`.
  A platform gate on the closing declaration is a second attribute,
  `#[cfg(test)] #[cfg(unix)]`, not `#[cfg(all(test, unix))]`: clippy's
  `tests_outside_test_module` only recognizes a bare `cfg(test)`, and reports
  every test under the combined form.
- `cfg(any(test, feature = "mock"))` is production code: a feature turns it on
  outside tests.
- `cfg_attr(test, …)` adds attributes rather than code, and is allowed
  anywhere.
- `cfg(not(test))` is not allowed.
  Behavior that differs under test is a dependency to inject, not a second
  version compiled for tests.

In a production file, nothing else may require `test`: no `mod tests { … }`
block, and no test-only item, field, variant, match arm, statement, or `use`.
A `cfg!` check naming `test`, such as `if cfg!(test)`, is not allowed either.

A file named `tests.rs`, `*_tests.rs`, or `test_support.rs` is only ever reached
through `#[cfg(test)]`, so a declaration that forgets the attribute is reported
rather than compiled into production.

`#[test]` functions (including attributes whose path ends in `test`, such as
`#[tokio::test]`) appear only in files named `tests.rs` or `*_tests.rs`.
`test_support.rs` contains none.

`mod.rs` files are not used: `foo/mod.rs` is `foo.rs`, so `foo_tests.rs` and
`foo/tests.rs` each have one place.

The layout applies to every crate in the workspace, `crates/contrib` and
`.config/jp/tools` included.

## Moving test-only code

In order of preference:

1. Delete it, when tests can use the production API instead.
2. Inject the dependency when the item substitutes one implementation for
   another (such as a clock, a process runner, or a provider).
3. Move it into the module's own test file, when only that module's tests use
   it.
   The test module is a child module, so it still reaches the parent's private
   items.
4. Move it into `foo/test_support.rs`, declared from `foo/tests.rs`, when other
   modules' tests use it, or when it is a test double.
   They name it `foo::tests::test_support::…`, and it can still reach `foo`'s
   private items, as any descendant can.

Replace test-only `PartialEq` impls that compare `Debug` output with
`assert_matches!` at the call sites where possible, or move the impl into a test
file.

## The check

`crates/internal/test-layout` checks the layout.
It walks the library, binary, and proc-macro targets of every workspace member
from their crate roots, following each `mod` declaration the way rustc resolves
it, and prints each breach as `file:line: message`:

```sh
cargo run --quiet --package test-layout
```

It exits 0 when the workspace follows the layout, 1 when it does not, and 2 when
it cannot run.
`just lint-ci` runs it, and CI fails on any breach.

A `mod.rs` is reported by `clippy::mod_module_files`, which is denied in the
workspace lints, rather than by `test-layout`.

`clippy::tests_outside_test_module` is denied too, so a `#[test]` outside a
`#[cfg(test)]` module fails `cargo clippy`.
The lint also fires on every test in an integration test under `tests/`
([rust-clippy#11024]), so each of those files carries an `#![expect]` for it.

[rust-clippy#11024]: https://github.com/rust-lang/rust-clippy/issues/11024
