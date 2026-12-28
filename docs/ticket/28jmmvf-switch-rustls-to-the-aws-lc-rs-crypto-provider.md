# Switch rustls to the aws-lc-rs crypto provider

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=llm
- **Label**: domain=mcp
- **Label**: package=bookworm
- **Label**: package=jp-serve-chat
- **Label**: package=jp_cli
- **Label**: package=jp_github
- **Label**: package=jp_llm
- **Label**: package=jp_mcp
- **Label**: package=jp_openrouter
- **Label**: package=jp_test
- **Label**: type=task
- **Parent**: T-28jmjdx

Six manifests in this repository enable the `rustls-tls` feature on `reqwest`
(which aliases `rustls-tls-webpki-roots` and pulls in `ring`): `jp_github`,
`jp_mcp`, `jp_openrouter`, `bookworm`, `jp-serve-chat`, and `.config/jp/tools`.
Three pinned Git forks in `Cargo.toml` also pull `ring` into `Cargo.lock`:

- `JeanMertz/ollama-rs` (`62701482`), enabled via `features = ["rustls"]` in
  `jp_llm`, which maps to `reqwest/rustls-tls`.
- `JeanMertz/gemini-client` (`6e6d6718`), used by `jp_llm`, which hardcodes
  `reqwest` `features = ["json", "stream", "rustls-tls"]`.
- `JeanMertz/httpmock` (`fa299e96`), used by `jp_test` with `features =
  ["record", "webpki-roots"]`, where `record` enables `proxy` -> `remote-https`
  -> `rustls/ring` and `hyper-rustls/ring`.

`reqwest` 0.12.28 provides `rustls-tls-webpki-roots-no-provider` (preserving
bundled WebPKI roots, unlike `rustls-tls-no-provider`, which aliases manual
roots) and depends on `rustls` with `default-features = false`.
Starting in `rustls` 0.23.48, `rustls::crypto::aws_lc_rs::default_provider()`
places `X25519MLKEM768` first unconditionally without needing the
`prefer-post-quantum` feature.

- [ ] Replace `rustls-tls` with `rustls-tls-webpki-roots-no-provider` on
      `reqwest` in `jp_github`, `jp_mcp`, `jp_openrouter`, `bookworm`,
      `jp-serve-chat`, and `.config/jp/tools`
- [ ] Update the `JeanMertz/ollama-rs`, `JeanMertz/gemini-client`, and
      `JeanMertz/httpmock` forks so none enables `reqwest/rustls-tls`,
      `rustls/ring`, or `hyper-rustls/ring`
- [ ] Update `rustls` to 0.23.48 or later, enable `rustls`'s `aws-lc-rs`
      feature, and install
      `rustls::crypto::aws_lc_rs::default_provider().install_default()` at
      startup in each binary (and test harness) that opens TLS connections
- [ ] Confirm `ring` is removed from `Cargo.lock`, ban `ring` in `deny.toml`,
      and fail CI if `ring` reappears in `Cargo.lock` (since `deny-ci` runs
      `cargo deny check` without `--all-features`)
- [ ] Test that a `jp` HTTP client offers `X25519MLKEM768` first (for example
      against a local server accepting both `X25519` and `X25519MLKEM768`, so a
      classical-first regression does not pass via `HelloRetryRequest`)
- [ ] Build on every CI target, because `aws-lc-rs` compiles C code

`ring` also keeps `getrandom` 0.2 in the dependency graph (T-0jrnyy1).
