# Remove duplicated test helpers across test files

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: domain=tooling
- **Label**: package=jp_tool
- **Label**: type=task

Many test files define the same small helper for themselves.
Find the helpers that recur, give each a single home, and replace the copies in
one pass.

## The case that prompted this

A tool returns a `jp_tool::Outcome`: `Success { content }`, `Error { message, ..
}`, or `NeedsInput`.
`Outcome` has `into_content` and `unwrap_content` for the success case, but
nothing for the error case, so each test file that asserts on a failure writes
its own `error_message`:

- `.config/jp/tools/src/cargo/install_tools_tests.rs`: `fn
  error_message(Outcome) -> String`
- `.config/jp/tools/src/cargo/update_tests.rs`: `fn error_message(&Outcome) ->
  &str`
- `.config/jp/tools/src/plan_tests.rs`, `web/fetch/pdf_tests.rs`: `fn
  error_message(ToolResult) -> String`
- `.config/jp/tools/src/swift/test_support.rs`: shared by the four `swift` test
  files
- `.config/jp/tools/src/bash_tests.rs`: the same thing, named `message`
- `crates/plugins/command/{rfd,ticket,wiki}/src/tool_tests.rs`: the same match,
  inline in a helper

`unwrap_content` panics via a bare `unwrap()` without showing the actual
outcome, so several files also define their own `content` helper to include it
in the panic message (`plan_tests.rs`, `pdf_tests.rs`,
`fs/create_file_tests.rs`, `fs/delete_file_tests.rs`).
Some helpers return the text of either variant
(`debug_app/{profile,quit,report,screenshot}_tests.rs`, `fs/read_file_tests.rs`,
`fs/move_file_tests.rs`); those do a different job and may stay local.

A starting point, not a decision: add `into_error_message` and
`unwrap_error_message` to `Outcome`, make both `unwrap_*` methods panic with the
actual outcome, and delete the copies.
Whether panicking accessors belong in `jp_tool`'s public API, or behind a
`fixtures` feature, is for this ticket to settle.

## Other candidates

Seen while moving test code for T-1haqsmg, not counted:

- `fn ctx()` building a `jp_tool::Context`, in many `.config/jp/tools` test
  files.
- `make_id` building a `ConversationId`, in several `jp_cli` test files.
- `parse_query`, in both `jp_cli/src/cmd/query/compose_tests.rs` and
  `query_tests.rs`.

## Where shared helpers go

W-0e0vd74 defines where shared test helpers live.
Helpers shared within a single crate go in that module's `test_support.rs`.
Helpers needed by other crates' tests go behind a crate feature: `mock` for
substitute implementations of a trait (as in `jp_clock` and `jp_process`),
`fixtures` for constructors and fixtures (as in `jp_config`, `jp_conversation`
and `jp_tool`).
Merging two copies is only worth it when they do the same job; a shared helper
with a flag to cover both is worse than the two copies.

## Survey and decisions

Each crate-local helper lives in a `test_support.rs` declared from its module's
`tests.rs` (see W-0e0vd74); crate-root helpers live in `lib/test_support.rs`.

**`Outcome` accessors**, 20 copies: `error_message`, `message`, `content`,
`unwrap_content`, `unwrap_success`, `unwrap_error`, `unwrap_needs_input`, and
`question`, in `bash`, `cargo/{install_tools,update}`, `plan`, `web/fetch/pdf`,
`swift.rs` (used by the four `swift` test files),
`fs/{create_file,delete_file,move_file}`, and the `rfd`, `ticket`, and `wiki`
plugin tool tests.
Home: `jp_tool`'s `fixtures.rs`, compiled under `cfg(any(test, feature =
"fixtures"))` like the fixtures in `jp_config` and `jp_conversation`, as
inherent methods on `Outcome`: `unwrap_content`, `unwrap_error_message`,
`unwrap_question`, and `into_content`.
Each `unwrap_*` panics with the actual outcome and carries a `qual:allow` marker
for that panic, since rustqual counts feature-gated code as production.
rustqual's DRY pass (`.config/rustqual/dry.toml`) excludes `**/fixtures.rs`
alongside `**/test_support.rs`: because every caller lives in an excluded test
file, the pass would otherwise report those fixtures as dead code.
No production code calls any of them, so they stay out of the public API.
`into_error_message` and `into_question` were not added; nothing needs them.
The `debug_app/*` and `fs/read_file` helpers that return either variant's text
stay local.

**`ctx()` building a `jp_tool::Context`** in `.config/jp/tools`, 18 helpers, 14
of them replaced:

- `() -> (Utf8TempDir, Context)`, 7 identical copies
  (`cargo/{check,format,install_tools,update}`, `fs/modify_file`, `markdown`,
  `unix/utils`): `crate::tests::test_support::temp_context()`.
- `create_file`'s `run_ctx(dir)` and `swift/test`'s `ctx_in(root)`:
  `crate::tests::test_support::context(root)`.
- `() -> Context` rooted at `/repo`, 5 copies in the `swift` tests:
  `swift::tests::test_support::ctx()`, which also replaces that file's
  `error_message`.
- Left local: `bash`'s `ctx(dir, access)` and `create_file`'s `format_ctx` (one
  of each), and the integration tests' `ctx(root)` in `tests/code_tests.rs` and
  `tests/git_tests.rs` (separate test binaries, and `code_tests` canonicalizes
  the root).

**`make_id(secs) -> ConversationId`**, 16 identical copies in `jp_cli`, plus
`dispatch_tests`' `conversation_id(secs)`, which does the same job: home
`jp_cli::tests::test_support::make_id`.

**`parse_query`** in `cmd/query/compose_tests.rs` and `cmd/query_tests.rs`, the
same job: home `cmd::query::tests::test_support`, with the `parsed_query` and
`query_from` helpers it is built on.

Not helpers, so not counted: inline `let Outcome::Error { message, .. } = …
else { panic!() }` matches, and inline `Context { … }` literals (`cargo/test`,
`cargo_tests`, `fs/read_file`, and others).

- [x] Survey test helpers defined in more than one test file, and list them here
- [x] Decide each one's home, and its name and signature
- [x] Replace the copies
