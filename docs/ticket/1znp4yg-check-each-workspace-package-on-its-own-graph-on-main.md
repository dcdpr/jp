# Check each workspace package on its own graph on main

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=tooling
- **Label**: type=task

CI only builds the workspace with unified features, so a crate that relies on a
dependency feature enabled only by another member compiles in CI but fails when
built alone.
`just install-all` hit this in #1439: `jp_tool` used `IndexMap<K, V>` without
enabling `indexmap/std` (the workspace declares `indexmap` with
`default-features = false`), and only `schematic_types` enabled `std`.
`cargo install --path crates/contrib/grizzly` failed with E0107.

No existing job catches this.
The Linux `test` job builds the whole workspace, and the Windows PR job sets
`CARGO_RESOLVER_FEATURE_UNIFICATION=workspace` (`.github/workflows/rust.yml`),
which forces the workspace-wide feature set.

Add a job that runs on pushes to `main`:

```sh
cargo hack check --workspace --locked
```

This checks each package on its own with default features, the same dependency
graph that `cargo install --path` resolves.

Out of scope: `--feature-powerset`.
`schematic` alone has 11 features (2048 combinations), and most other crates
only have a test-only `fixtures` feature.
`--each-feature` can follow once the base check is green.

- [ ] Install `cargo-hack` through the justfile; if its releases lack signatures
      that `cargo binstall --only-signed` accepts, special-case it like
      `cargo-llvm-cov`
- [ ] Add a `just` recipe that runs the check
- [ ] Add a main-only job to `rust.yml` that does not set
      `CARGO_RESOLVER_FEATURE_UNIFICATION`
- [ ] Fix or `--exclude` (with a reason) any package that fails on the first run
