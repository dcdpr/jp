# Switch rustls to the aws-lc-rs crypto provider

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=llm
- **Label**: domain=mcp
- **Label**: package=jp_cli
- **Label**: package=jp_github
- **Label**: package=jp_llm
- **Label**: package=jp_mcp
- **Label**: package=jp_openrouter
- **Label**: type=task
- **Parent**: T-28jmjdx

`jp_github`, `jp_mcp`, and `jp_openrouter` enable the `rustls-tls` feature on
`reqwest`, which pulls in `ring`, and `jp_llm` enables the `rustls` feature of
the `ollama-rs` fork.

`reqwest` 0.12.28 provides `rustls-tls-*-no-provider` features, so JP can switch
providers without upgrading to `reqwest` 0.13.
Starting in 0.23.48, `rustls` prefers `X25519MLKEM768` regardless of its enabled
features.

- [ ] Select the `rustls-tls-*-no-provider` features on `reqwest` in every crate
      that enables a `rustls-tls` feature
- [ ] Check which `reqwest` features the `ollama-rs` fork enables, and update
      the fork if it pulls in `ring`
- [ ] Add `aws-lc-rs`, and install it as the process default provider at startup
      in each binary that opens TLS connections
- [ ] Update `rustls` to 0.23.48 or later
- [ ] Confirm `ring` is removed from `Cargo.lock`, and fail CI if it returns
- [ ] Test that a `jp` HTTP client negotiates `X25519MLKEM768` with a local
      server that offers it
- [ ] Build on every CI target, because `aws-lc-rs` compiles C code

`ring` also keeps `getrandom` 0.2 in the dependency graph (T-0jrnyy1).
