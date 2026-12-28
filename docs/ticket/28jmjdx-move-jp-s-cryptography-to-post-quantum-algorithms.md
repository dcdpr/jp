# Move JP's cryptography to post-quantum algorithms

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=llm
- **Label**: domain=mcp
- **Label**: domain=plugins
- **Label**: type=tracking

Every TLS key exchange JP performs is classical.
An NSA advisory from 2026-12-02 asks for an immediate move to post-quantum
cryptography, and [Filippo Valsorda reads it][nsa] as saying that 256-bit
elliptic curves (X25519, P-256, Ed25519) are weaker than assumed.
`rustls` and OpenSSH prefer a hybrid ML-KEM key exchange by default, and
`rustls`, OpenSSH, and GitLab have added ML-DSA for authentication.

This ticket tracks migrating JP's existing public-key cryptography off
classical-only algorithms, so that none stays classical by oversight.

## Where JP stands

- **Outgoing HTTPS.** Requests to LLM providers, HTTP MCP servers, GitHub, and
  the plugin registry go through `reqwest` 0.12.28 and `rustls` 0.23.46 with the
  `ring` crypto provider.
  `ring` does not support ML-KEM, so every key exchange is classical.
  `rustls` 0.23.48 deprecates the `ring` provider [for that reason][rust].
- **Blob encryption.** Draft D55 encrypts blobs to classic `age1...`,
  `ssh-ed25519`, and legacy `age1yubikey1...` recipients rather than
  post-quantum hybrid recipients.
- **Runner connections.** Runner connections do not exist in JP yet.
  Their design RFD specifies TLS 1.3 with `X25519MLKEM768` and ML-DSA-65 from
  the start (building on the `aws-lc-rs` provider from T-28jmmvf) and carries
  its own handshake and classical-downgrade rejection tests once accepted, so
  there is no existing classical runner implementation to migrate here.
- **Integrity checks.** Plugin binaries and MCP servers are pinned by SHA-256
  checksum, which the advisory does not affect.
  RFD 123 plans release attestations signed by Sigstore outside JP.

## Decisions

- **One crypto provider.** Every `rustls` connection in JP uses `aws-lc-rs`.
  It is the default provider for `rustls` and `reqwest` 0.13, and supports
  ML-KEM and ML-DSA.
  It compiles C code, as `ring` does.
  `graviola` builds with `rustc` alone and supports hybrid key exchange, but not
  ML-DSA.
- **Hybrid key exchange.** JP offers `X25519MLKEM768` first on every connection
  it opens, and accepts nothing else on a runner connection to a worker.

## Outside JP

- `git` and `ssh` use the user's OpenSSH installation.
- Provider server certificates stay classical until public certificate
  authorities issue post-quantum certificates.

## Done when

Every ticket under this one is closed and `ring` is out of the dependency graph.

[nsa]: https://words.filippo.io/nsa-advisory/
[rust]: https://rustfoundation.org/media/rust-post-quantum-cryptography-and-you/
