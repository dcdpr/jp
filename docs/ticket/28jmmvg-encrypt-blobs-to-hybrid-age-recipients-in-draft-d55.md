# Encrypt blobs to hybrid age recipients in draft D55

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=storage
- **Label**: type=task
- **Parent**: T-28jmjdx

Draft D55 encrypts blobs to `age` recipients and its example configuration uses
three non-post-quantum recipient types: classic `age1...` (X25519), `ssh-ed25519
...`, and `age1yubikey1...` (legacy non-hybrid plugin recipient).

`age` 1.3 and the Rust `age` 0.13.0 crate support post-quantum hybrid ML-KEM-768
recipients (`age1pq1...` and `age1tagpq1...`), and `age` 1.4 / `rage` 0.13.0
generate hybrid keys by default and deprecate encrypting to legacy keys (marking
SSH key encryption as retired).
Unlike the CLI tools, the `age` 0.13.0 Rust library prints no stderr warnings
when encrypting to legacy or non-post-quantum plugin recipients, and gates
classic X25519 encryption and SSH recipients behind optional `legacy` and `ssh`
Cargo features.

- [ ] Replace all three legacy example recipients in draft D55 (`age1...`,
      `ssh-ed25519`, and `age1yubikey1...`) with post-quantum recipients
      (`age1pq1...` / `age1tagpq1...`)
- [ ] Specify D55's policy across all three non-post-quantum recipient classes:
      classic `age1...`, `ssh-*` (including whether to omit `age`'s `legacy` and
      `ssh` Cargo features since D55 has no pre-existing blobs), and
      `age1<plugin>1...` plugin recipients that do not assert the C2SP
      `postquantum` label
- [ ] If D55 permits any legacy or unverified plugin recipient with a warning,
      specify the JP diagnostic (since the `age` library emits none) and how
      blobs encrypted to legacy recipients are re-encrypted
