# Four editor tests never run under #[test(serial(...))]

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-05
- **Label**: domain=tooling
- **Label**: package=jp_config
- **Label**: type=bug

`crates/jp_config/src/editor_tests.rs` has 16 test attributes, but `cargo_test`
with the filter `editor::tests` runs 12 of them.
The four that never run are the ones written as `#[test(serial(env_vars))]`
(lines 310, 334, 348 and 363):

- `command_env_preserves_args_and_forwards_path`
- `command_env_skips_unbalanced_quoting`
- `command_env_skips_missing_binary`
- `resolve_reports_the_env_program`

The file imports `test_log::test`, and that attribute with an argument compiles
without a warning but produces no test.

Found while adding a test with the same attribute to
`crates/jp_config/src/lib/tests.rs`: a filter matching its name selected no
tests.
Written as `#[test]` followed by `#[serial(env_vars)]`, it ran and failed
against a deliberately broken implementation, as it should.

## Fix

Rewrite the four as `#[test]` plus `#[serial(env_vars)]`, run them, and fix
whatever they then report: they have not run since they were written.
These four are the only uses of `#[test(serial(` in the workspace.
