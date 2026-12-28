# Encrypt blobs to hybrid age recipients in draft D55

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=storage
- **Label**: type=task
- **Parent**: T-28jmjdx

Draft D55 encrypts blobs to `age` recipients and shows classic `age1…` keys,
which are X25519.
`age` 1.3 added hybrid ML-KEM-768 recipients (`age1pq1…`), and `age` 1.4
generates hybrid recipients by default and warns when a classic key is used.

- [ ] Confirm the Rust `age` crate reads and writes hybrid recipients
- [ ] Make hybrid recipients the default in draft D55 config and examples
- [ ] Specify whether D55 rejects or warns on classic and SSH key recipients
- [ ] Specify how blobs encrypted to classic recipients are re-encrypted
