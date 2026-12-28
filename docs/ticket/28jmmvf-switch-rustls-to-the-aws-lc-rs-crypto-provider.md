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

`jp_github`, `jp_mcp`, and `jp_openrouter` select reqwest's `rustls-tls`
feature, which brings `ring`, and `jp_llm` enables the `rustls` feature of the
`ollama-rs` fork.

reqwest 0.12.28 has `rustls-tls-*-no-provider` features, so the provider can
change without a move to reqwest 0.13. rustls prefers `X25519MLKEM768` whatever
its features from 0.23.48 on.

- [ ] Select the `no-provider` rustls features of reqwest in every crate that
      sets one
- [ ] Check which reqwest features the `ollama-rs` fork enables, and change the
      fork if it brings `ring`
- [ ] Add `aws-lc-rs`, and install it as the process default provider at the
      start of each binary that opens a connection
- [ ] Update rustls to 0.23.48 or later
- [ ] Confirm `ring` is gone from `Cargo.lock`, and fail CI when it returns
- [ ] Test that a `jp` HTTP client negotiates `X25519MLKEM768` with a local
      server that offers it
- [ ] Build on every CI target, since `aws-lc-rs` compiles C

`ring` is also what holds `getrandom` 0.2 in the graph (T-0jrnyy1).
