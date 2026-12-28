# Encrypt blobs to hybrid age recipients in draft D55

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-25
- **Label**: domain=storage
- **Label**: type=task
- **Parent**: T-28jmjdx

Draft D55 encrypts a blob to `age` recipients and shows classic `age1…` keys,
which are X25519.
`age` 1.3 added hybrid ML-KEM-768 recipients (`age1pq1…`), and 1.4 generates
them by default and warns when a classic key is used.

- [ ] Confirm the Rust `age` crate reads and writes hybrid recipients
- [ ] Make hybrid recipients the default in D55, in its examples and its config
- [ ] Say what D55 does with a classic recipient or an SSH key recipient: refuse
      it or warn
- [ ] Say how a blob encrypted to a classic recipient is encrypted again
