# Let the assistant run the checks CI runs

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=tooling
- **Label**: type=enhancement

An assistant working in this repository checks its work with `cargo_check`,
`cargo_format`, and `cargo_test` (`.config/jp/tools/src/cargo/`).
Those cover part of what `.github/workflows/rust.yml` and `web.yml` run.
A change can pass all three tools and still fail a CI job that the assistant had
no way to run.

T-24t2b2p ended that way.
`test-layout`, `shear`, and `insta` were checked by reading the code, and the
Markdown formatting of two hand-edited wiki pages was not checked at all.

Done when a change that passes the assistant's tools passes every Linux job of
the `rust` and `web` workflows, except `vet` and `coverage`.

## What is covered today

| CI job         | Recipe            | Assistant tool                                |
| -------------- | ----------------- | --------------------------------------------- |
| `lint`         | `lint-ci`         | `cargo_check`, for the workspace clippy only  |
| `fmt`          | `fmt-ci`          | `cargo_format`                                |
| `fmt-comments` | `fmt-comments-ci` | `cargo_check`, `cargo_format`                 |
| `fmt-markdown` | `fmt-markdown-ci` | `markdown_format`, in personas that enable it |
| `typecheck-js` | `typecheck-js-ci` | none                                          |
| `test`         | `test-ci`         | `cargo_test`                                  |
| `docs`         | `docs-ci`         | `cargo_check`                                 |
| `deny`         | `deny-ci`         | none                                          |
| `insta`        | `insta-ci`        | none                                          |
| `shear`        | `shear-ci`        | none                                          |
| `qual`         | `qual-ci`         | `cargo_check`                                 |
| `site`         | `site-ci`         | `cargo_check`, for `jp_site_is_synced` only   |
| web            | `lint-web-ci`     | `cargo_check`, with its `wasm` check          |
| web            | `test-web-ci`     | `cargo_test`, with its browser tests          |
| web            | `build-web-ci`    | none                                          |

`lint-ci` does more than the workspace clippy run, and `cargo_check` runs none
of it:

- a search for `env!("CARGO_MANIFEST_DIR")`
- a search for `#[cfg(test)]` in a binary that sets `test = false`
- a search for crates that read files outside their own directory
- `cargo run --package test-layout`
- clippy for `jp_mcp` with `--no-default-features --features client`, and for
  `jp_plugin` on its own

## Not part of this

- **Windows.** The `test (windows)` job needs a Windows machine.
- **`vet`.** A maintainer vets each dependency by hand, and the assistant
  reports the crates a change adds.
- **`coverage`.** The job runs the tests again under instrumentation, and `test`
  already reports a failing test.

## Notes for the change

- The `*-ci` recipes in the `justfile` are what the workflow runs (`just
  <task>-ci`).
  A check that calls the recipe cannot drift from CI.
  `cargo_check` copies the flags of `docs-ci` and `lint-ci` instead, and the
  `justfile` asks for the two to be kept in sync by hand.

- The recipes install their tools on first use (`cargo-shear`, `cargo-insta`,
  `cargo-deny`), which needs the network.

- `cargo_check` is run after most edits and takes under a minute.
  `shear`, `insta`, and `deny` are slower, and belong in a check the assistant
  runs once before handing work over, not in every `cargo_check`.

- A pull request runs `shear-ci source`.
  The `expand` scope compiles every crate and runs on `main` only.

- The recipes build with their own cargo profiles (`lint`, `nextest`, `docs`),
  so a first run compiles from cold when the tools use another profile.

- [ ] Run the rest of `lint-ci`: the three searches, `test-layout`, and the two
      narrowed clippy runs

- [ ] Run `shear` in `source` scope, `insta`, and `deny`

- [ ] Check the formatting of standalone Markdown files

- [ ] Run `typecheck-js` and `build-web-ci` when a change touches their inputs

- [ ] Report a failing job the way `cargo_check` reports its notes, with the
      output truncated

- [ ] Say in the tool descriptions and the `rust-development` skill which CI
      jobs each tool covers

Related: T-0gmdnnp moves the same `*-ci` recipes into a module of their own.
