# RFD 161: Secure Runner Connections

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-28
- **Requires**: [RFD 156], [RFD 160]
- **Summary**: Secures Host-to-worker streams with post-quantum TLS 1.3 and
  ML-DSA-65 raw public keys verified by reported or pinned fingerprints.

## Summary

Every connection between a JP Host and a `jp-worker` execution environment ([RFD
159]) is wrapped in TLS 1.3 using the post-quantum hybrid key exchange
`X25519MLKEM768` and mutual authentication with ML-DSA-65 raw public keys ([RFC
7250]) verified by SHA-256 fingerprint.
By default, `jp-worker` generates an ephemeral key pair in memory on startup and
exchanges public-key fingerprints over the runner startup channel ([RFD 160]),
supporting disposable per-turn containers with zero pre-shared secrets.
Operators of persistent VMs or remote workers can pin fingerprints on both ends
using keys stored in the forward-compatible credential store ([RFD 156]).

## Motivation

A worker stream ([RFD 159], [RFD 160]) crosses a runner plugin process and any
intermediate network or relay hops between the Host and `jp-worker`.
Leaving that stream unencrypted and unauthenticated creates four exposures:

- **Confidentiality and tampering on the relay path.** A third-party runner
  plugin or an intermediate cloud relay can read or alter project file contents,
  tool arguments, MCP responses, and `EnvironmentInfo`.
- **Unauthenticated worker access.** Without client authentication, anyone who
  reaches `jp-worker`'s input stream can execute arbitrary commands inside the
  checkout.
- **Post-quantum and curve risk.** Streams recorded in transit can be decrypted
  later if protected only by classical elliptic-curve exchanges (`T-28jmjdx`).
- **Disposable sandboxes cannot pre-share static keys.** A container created per
  turn (`docker run --rm`, `lifecycle = "turn"` in [RFD 160]) starts from a
  shared read-only image that must not bake in a private key, so static key
  pairing alone cannot serve as the default.

## Design

### User-facing behavior

By default, securing a runner connection requires no user setup.
On first use of any runner plugin, the Host generates and stores a persistent
Host ML-DSA-65 key pair in `credentials.json` ([RFD 156]), exchanges public-key
fingerprints with the freshly spawned `jp-worker` during runner startup, and
completes a mutual TLS 1.3 handshake before sending any [RFD 159] frame.
A peer presenting any other key is rejected immediately:

```txt
error: `jp-worker` on runner `ssh` presented key sha256:9f2c..., expected
sha256:41a8... reported during startup
```

Operators of persistent VMs or remote servers who want to remove the runner's
startup channel from trust can pin keys once on both ends:

```sh
# Generate a persistent worker key on the remote machine and print its digest:
ssh springfield jp-worker key

# Authorize this Host's public key on the remote worker:
ssh springfield jp-worker authorize "$(jp host worker-key)"
```

```toml
[plugins.runner.ssh]
worker_key = "sha256:<64 hex characters>"
```

When `worker_key` is set, the Host ignores the fingerprint reported by the
runner plugin and accepts only the configured digest.
When `jp-worker` has stored authorized Host fingerprints, it ignores `--accept`
from its command line and accepts only an authorized Host key.

### Reported versus pinned fingerprints

| Aspect                   | Reported (default)                    | Pinned                              |
| ------------------------ | ------------------------------------- | ----------------------------------- |
| Host expects             | Fingerprint in runner `ready`         | `plugins.runner.<name>.worker_key`  |
| Worker expects           | `--accept <fingerprint>` CLI flag     | Stored `authorized_key` entries     |
| Worker private key       | Generated at startup in memory        | Stored in worker `credentials.json` |
| User setup               | None (supports `--rm` containers)     | One-time fingerprint exchange       |
| Startup trust assumption | Integrity of runner's startup channel | Integrity of out-of-band pin setup  |

Notice that in the reported flow **only public-key SHA-256 fingerprints** cross
the runner's startup channel; neither private key ever leaves the process that
generated it.
Passive eavesdropping on the startup channel yields no ability to decrypt or
impersonate either end, and once the TLS 1.3 handshake completes, even an
untrusted data relay carrying the turn stream cannot read or modify frames.

### Handshake integration with RFD 160 and RFD 159

1. **`init` to runner plugin ([RFD 160]):** Gains `host_key: "sha256:<64-hex>"`,
   the SHA-256 digest of the Host's ML-DSA-65 public key.
2. **Worker startup ([RFD 159]):** The runner launches `jp-worker --root <root>
   --accept <host_key>`.
   `jp-worker` loads its stored `worker` key if one exists (or generates an
   ephemeral ML-DSA-65 key pair in memory) and writes a single cleartext
   preamble line on `stdout` before switching `stdin`/`stdout` to TLS 1.3 server
   mode:
   ```json
   {"type":"key","fingerprint":"sha256:<64 hex characters>"}
   ```
3. **`ready` from runner plugin ([RFD 160]):** The runner reads that preamble
   line from `jp-worker`, includes `worker_key: "sha256:<64-hex>"` in its
   `ready` response to the Host, and enters raw byte pass-through mode.
4. **TLS 1.3 handshake:** The Host (TLS client) and `jp-worker` (TLS server)
   complete mutual TLS 1.3 directly over the pass-through stream and run [RFD
   159]'s multiplexed `init` -> `ready` control and data frames inside TLS.

### Cryptographic profile

TLS 1.3 is implemented in `jp_environment` via `rustls` with the `aws-lc-rs`
crypto provider:

- **Key exchange:** `X25519MLKEM768` exclusively ([FIPS 203]).
  No classical-only group is offered or accepted, preventing downgrade attacks.
- **Peer authentication:** Mutual ML-DSA-65 ([FIPS 204]) raw public keys ([RFC
  7250]), verified on both ends by exact `sha256:<64-hex>` SubjectPublicKeyInfo
  digest match with no certificate authorities, X.509 names, or expiration
  dates.
- **Session policy:** Full handshake on every connection (no TLS session
  resumption and no 0-RTT early data).
  Because [RFD 160]'s `warm` lifecycle reuses one connection across turns, the
  ~13 KB post-quantum handshake runs once per environment lease rather than on
  every tool call.
- **Truncation detection:** A stream that reaches EOF without a TLS
  `close_notify` alert or clean worker shutdown fails the active operation as an
  unexpected disconnect.

### Credential store entries ([RFD 156])

Keys and authorized fingerprints live in `credentials.json` using two entry
kinds under [RFD 156]:

| `kind`           | Fields                                         | Identity within `kind` |
| ---------------- | ---------------------------------------------- | ---------------------- |
| `key`            | `role` (`"host"` or `"worker"`), `algorithm`   | `role`                 |
|                  | (`"ml-dsa-65"`), PKCS#8 private key bytes      |                        |
| `authorized_key` | `role` (`"worker"`), `fingerprint`, `added_at` | `role`, `fingerprint`  |

### Local testing parity

`LocalEnvironment` ([RFD 159]) runs in-process without a byte stream in normal
use; `jp_environment`'s compliance suite runs `RemoteEnvironment` and
`WorkerServer` over an in-memory stream wrapped in this exact TLS 1.3 layer
(with ephemeral in-memory keys, wrong-fingerprint rejection, classical-only
downgrade rejection, and mid-stream byte corruption tests).

## Drawbacks

### Default mode trusts startup-channel integrity

Without `worker_key` pinning, a compromised runner plugin binary or an active
MITM on the runner's startup channel can substitute its own key fingerprint.
[RFD 077] binary admission guards the plugin binary on the Host, and
`worker_key` pinning eliminates startup-channel trust for persistent machines.

### `aws-lc-rs` compiles C code

Building `jp` and `jp-worker` requires a C toolchain (`aws-lc-rs` supports and
tests `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` without
requiring CMake or Go on packaged releases).

### No classical signature composite in authentication

`X25519MLKEM768` protects confidentiality if either X25519 or ML-KEM-768 holds,
whereas handshake authentication relies on ML-DSA-65 alone because `aws-lc-rs`
and `rustls` do not implement composite ML-DSA + Ed25519 signatures
([aws-lc-rs#1385]).

## Alternatives

### Noise protocol (`snow` or `clatter`)

`snow` lacks released ML-KEM and post-quantum static key authentication, and
`clatter` relies on unaudited custom hybrid patterns.
`rustls` with `aws-lc-rs` is already selected for JP's HTTPS stack
(`T-28jmjdx`).
Rejected.

### Pure-Rust `graviola` provider

`graviola` provides `X25519MLKEM768` in pure Rust without C compilation, but
lacks ML-DSA and supports only `x86_64` and `aarch64`.
Rejected.

### Trust on first use (TOFU)

Caching the first seen worker key fails for disposable per-turn containers where
every turn boots a fresh container with a new key, training users to bypass
key-mismatch errors.
Rejected.

### Host generates the worker private key

Generating the worker's private key on the Host and passing it to the guest in
`init` exposes a private key over the startup channel, allowing passive log or
channel readers to impersonate the worker.
Rejected.

### Optional cleartext mode

Allowing `tls = false` on runners maintains two framing paths and lets a
repository `.jp/config.toml` downgrade connection security.
Rejected.

## Non-Goals

- **Remote binary attestation:** Mutual TLS proves possession of the expected
  key, not hardware/TPM attestation of the guest OS or `jp-worker` binary.
- **Traffic-analysis padding:** Frame sizes and timing remain observable to the
  runner transport.
- **Frontend-to-Host network authentication:** Securing `jp` CLI to a remote `jp
  host` is delegated to the configured transport (such as SSH) in [RFD 158].

## Risks and Open Questions

### `rustls` RFC 7250 raw public key wiring with ML-DSA-65

`rustls` 0.23.49+ includes both RFC 7250 raw public key support
(`ResolvesClientCert` / `ServerCertVerifier` with
`AlwaysResolvesClientRawPublicKeys`) and ML-DSA-65 signing in its `aws-lc-rs`
provider.
Phase 2 starts with a standalone handshake test combining both; if `rustls`
restricts raw public key SPKI parsing on ML-DSA OIDs, each end wraps the same
ML-DSA-65 key in a minimal self-signed certificate verified solely by SPKI
SHA-256 digest, keeping the user-visible `sha256:<hex>` fingerprint format
identical.

### Replacing a pinned worker machine

Because conversations pin their configuration, rotating a persistent VM whose
`worker_key` was set in `.jp/config.toml` requires either copying the worker's
`credentials.json` to the replacement VM or updating
`plugins.runner.<name>.worker_key` on existing conversations via `--cfg`.

## Implementation Plan

### Phase 1: Key entries in `jp_credentials` and `jp host worker-key`

Add the `key` and `authorized_key` entry kinds to `jp_credentials` ([RFD 156]),
ML-DSA-65 key generation and `sha256:<hex>` SPKI fingerprinting, and `jp host
worker-key`.
Depends on [RFD 156] and `T-28jmmvf`.
Mergeable independently.

### Phase 2: Mutual TLS 1.3 stream wrapper in `jp_environment`

Implement the `rustls` + `aws-lc-rs` `X25519MLKEM768` / ML-DSA-65 raw-public-key
client and server wrappers in `jp_environment`, with unit tests covering valid
handshakes, wrong fingerprints, classical-only downgrade refusal, and
unterminated stream truncation.
Depends on Phase 1 and [RFD 159] Phase 2.
Mergeable independently.

### Phase 3: Default reported fingerprints across runners

Add `host_key` and `worker_key` to [RFD 160]'s runner handshake, `--accept` and
the key preamble line to `jp-worker`, and preamble forwarding to
`jp-runner-ssh`, wrapping every `RemoteEnvironment` connection in TLS 1.3.
Depends on Phase 2 and [RFD 160] Phases 2 and 3.
Mergeable independently.

### Phase 4: Optional pinning (`worker_key`, `jp-worker key`, `authorize`)

Add `plugins.runner.<name>.worker_key` in `jp_config` and the `jp-worker key`
and `jp-worker authorize` subcommands, plus user documentation on reported
versus pinned trust.
Depends on Phase 3.
Mergeable independently.

## References

- [RFD 159]: Workspace Execution Environment (`jp_environment` and `jp-worker`).
- [RFD 160]: Turn Runners (`plugins.runner` and `jp-runner-ssh`).
- [RFD 077]: Plugin Configuration and Trust Policy.
- [RFD 156]: Forward-Compatible Credential Store.
- [RFD 158]: Remote Host Targeting and Thin CLI Client.
- [RFC 7250]: Using Raw Public Keys in Transport Layer Security (TLS).
- [FIPS 203] and [FIPS 204]: Module-Lattice-Based Key-Encapsulation (ML-KEM) and
  Digital Signature (ML-DSA) standards.
- [aws-lc-rs#1385]: Status of composite ML-DSA signature schemes.
- `T-28jmjdx` and `T-28jmmvf`: Post-quantum cryptography migration across JP.

[FIPS 203]: https://nvlpubs.nist.gov/nistpubs/fips/nist.fips.203.pdf
[FIPS 204]: https://nvlpubs.nist.gov/nistpubs/fips/nist.fips.204.pdf
[RFC 7250]: https://www.rfc-editor.org/rfc/rfc7250
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 156]: 156-forward-compatible-credential-store.md
[RFD 158]: 158-remote-host-targeting-and-thin-cli-client.md
[RFD 159]: 159-workspace-execution-environment.md
[RFD 160]: 160-turn-runners.md
[aws-lc-rs#1385]: https://github.com/aws/aws-lc-rs/issues/1385


