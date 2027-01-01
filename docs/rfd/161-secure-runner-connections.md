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
159]) runs inside TLS 1.3 with `X25519MLKEM768` hybrid post-quantum key exchange
and mutual authentication using ML-DSA-65 raw public keys ([RFC 7250]) verified
by SHA-256 fingerprint.
By default, `jp-worker` generates an ephemeral key pair in memory on startup and
exchanges public-key fingerprints over the runner startup channel ([RFD 160]),
so disposable per-turn containers need no pre-shared secrets.
Operators of persistent VMs or remote workers can pin fingerprints on both ends
using keys stored in `credentials.json` ([RFD 156]).

## Motivation

A worker stream ([RFD 159], [RFD 160]) crosses a runner plugin process and any
intermediate network or relay hops between the Host and `jp-worker`.
Leaving that stream unencrypted and unauthenticated creates three security
risks:

- **Confidentiality and tampering on the relay path.** A third-party runner
  plugin or an intermediate cloud relay can read or alter project file contents,
  tool arguments, MCP responses, and `EnvironmentInfo`.
- **Unauthenticated worker access.** Without client authentication, anyone who
  reaches the `jp-worker` input stream can execute arbitrary commands inside the
  checkout.
- **Post-quantum and curve risk.** Streams recorded in transit can be decrypted
  later if protected only by classical elliptic-curve exchanges (`T-28jmjdx`).

At the same time, static key pairing alone cannot be the default.
A disposable container created per turn (`docker run --rm`, `lifecycle = "turn"`
in [RFD 160]) starts from a shared read-only image that must not bake in a
private key.

## Design

### User-facing behavior

By default, securing a runner connection requires no user setup.
On first use of any runner plugin, the Host generates and stores a persistent
ML-DSA-65 key pair in `credentials.json` ([RFD 156]), exchanges public-key
fingerprints with the new `jp-worker` process during runner startup, and
completes a mutual TLS 1.3 handshake before sending any [RFD 159] frame.
A peer presenting any other key is rejected immediately:

```txt
error: `jp-worker` on runner `ssh` presented key sha256:9f2c..., expected
sha256:41a8... reported during startup
```

Operators of persistent VMs or remote servers who want to exclude the runner
startup channel from the trust boundary can pin keys once on both ends, placing
`worker_key` on the operator-owned runner destination ([RFD 160]):

```sh
# Generate a persistent worker key on the remote machine and print its digest:
ssh springfield jp-worker key

# Authorize this Host's public key on the remote worker:
ssh springfield jp-worker authorize "$(jp host worker-key)"
```

```toml
[runners.vm-a]
plugin = "ssh"
lifecycle = "warm"
worker_key = "sha256:<64 hex characters>"
options = { host = "springfield", root = "/work/project" }
```

When `worker_key` is set on `[runners.<name>]`, the Host ignores the fingerprint
reported by the runner plugin and accepts only the configured digest.
Once `jp-worker` has a stored `worker` key in its `credentials.json`, it
operates strictly in pinned mode: it ignores `--accept` on its command line and
accepts only Host keys recorded as `authorized_key` entries (refusing every
connection if its `authorized_key` list is empty rather than falling back to
`--accept`).

### Reported versus pinned fingerprints

| Aspect                   | Reported (default)                  | Pinned                                       |
| ------------------------ | ----------------------------------- | -------------------------------------------- |
| Host expects             | Fingerprint in runner `ready`       | `[runners.<name>].worker_key`                |
| Worker expects           | `--accept <fingerprint>` CLI flag   | Stored `authorized_key` entries (`--accept`  |
|                          |                                     | ignored; empty list refuses all connections) |
| Worker private key       | Generated at startup in memory      | Stored in worker `credentials.json`          |
| User setup               | None (supports `--rm` containers)   | One-time fingerprint exchange                |
| Startup trust assumption | Integrity of runner startup channel | Integrity of out-of-band pin setup           |

In the reported flow, only public-key SHA-256 fingerprints cross the runner
startup channel.
Neither private key leaves the process that generated it.
Passive eavesdropping on the startup channel cannot decrypt traffic or
impersonate either peer, and once the TLS 1.3 handshake completes, an untrusted
data relay carrying the turn stream cannot read or modify frames.

### Handshake integration with RFD 160 and RFD 159

1. **`init` to runner plugin ([RFD 160]):** The Host includes `host_key:
   "sha256:<64-hex>"`, the SHA-256 digest of its ML-DSA-65 public key.
2. **Worker startup ([RFD 159]):** The runner launches `jp-worker --root <root>
   --accept <host_key>`.
   `jp-worker` loads its stored `worker` key if one exists (entering pinned mode
   and ignoring `--accept`), or generates an ephemeral ML-DSA-65 key pair in
   memory (using `--accept`), and writes a single cleartext preamble line on
   `stdout` before switching `stdin`/`stdout` to TLS 1.3 server mode:
   ```json
   {"type":"key","fingerprint":"sha256:<64 hex characters>"}
   ```
3. **`ready` from runner plugin ([RFD 160]):** The runner reads that preamble
   line from `jp-worker`, includes `worker_key: "sha256:<64-hex>"` in its
   `ready` response to the Host, and enters raw byte pass-through mode.
4. **TLS 1.3 handshake:** The Host (TLS client) and `jp-worker` (TLS server)
   complete mutual TLS 1.3 directly over the pass-through stream and run the
   multiplexed [RFD 159] `init` -> `ready` control and data frames inside TLS.

### Cryptographic profile

TLS 1.3 is implemented in `jp_environment` via `rustls` with the `aws-lc-rs`
crypto provider:

- **Key exchange:** `X25519MLKEM768` exclusively ([FIPS 203]).
  Neither peer offers or accepts a classical-only group, which prevents
  downgrade attacks.
- **Peer authentication:** Mutual ML-DSA-65 ([FIPS 204]) raw public keys ([RFC
  7250]), verified on both ends by exact `sha256:<64-hex>` SubjectPublicKeyInfo
  digest match with no certificate authorities, X.509 names, or expiration
  dates.
- **Session policy:** Full handshake on every connection (no TLS session
  resumption and no 0-RTT early data).
  Because the `warm` runner lifecycle ([RFD 160]) reuses one connection across
  turns, the ~13 KB post-quantum handshake runs once per environment lease
  rather than on every tool call.
- **Truncation detection:** A stream that reaches EOF without a TLS
  `close_notify` alert or clean worker shutdown fails the active operation as an
  unexpected disconnect.

### Credential store entries ([RFD 156]) and crate boundaries

Keys and authorized fingerprints live in `credentials.json` using two entry
kinds under [RFD 156]:

| `kind`           | Fields                                         | Identity within `kind` |
| ---------------- | ---------------------------------------------- | ---------------------- |
| `key`            | `role` (`"host"` or `"worker"`), `algorithm`   | `role`                 |
|                  | (`"ml-dsa-65"`), PKCS#8 private key bytes      |                        |
| `authorized_key` | `role` (`"worker"`), `fingerprint`, `added_at` | `role`, `fingerprint`  |

Crate and process isolation rules:

- **`jp_environment` stays credential-store-free:** The TLS stream constructors
  in `jp_environment` take caller-supplied key material and expected peer
  fingerprints, so `jp_environment` does not depend on `jp_credentials` or
  `jp_config`.
- **`jp_credentials` drops `jp_config`:** `jp_credentials` receives the store
  directory path from its caller rather than calling
  `jp_config::fs::user_data_dir()`, allowing the `jp-worker` binary to load
  pinned keys through `jp_credentials` without linking `jp_config` ([RFD 159]).
- **Unreadable stored keys fail closed ([RFD 156] rule 3):** When no `key` entry
  exists for the active role on a fresh installation, the Host generates and
  stores a `host` key, and `jp-worker` generates an ephemeral key in memory.
  If a `key` or `authorized_key` entry exists in `credentials.json` and cannot
  be deserialized (for example after downgrading below a newer format or on file
  corruption), startup fails closed with an error; neither peer may overwrite
  the reserved entry or silently fall back to an ephemeral key.
- **Protecting persistent worker keys from tool children:** In default ephemeral
  mode, `jp-worker` stores nothing on disk.
  On a persistent machine with a stored `worker` key, spawned tool and MCP
  subprocesses must not be able to read or write `jp-worker`'s
  `credentials.json` (enforced via per-call OS sandboxing in [RFD 075] denying
  the worker data directory, or by running tool children under a separate
  unprivileged OS user).

### Local testing parity

`LocalEnvironment` ([RFD 159]) runs in-process without a byte stream rather than
paying TLS handshake overhead on every local tool invocation.
To maintain contract and security parity, the `jp_environment` compliance suite
runs the same behavioral tests across three targets:

1. `LocalEnvironment` (direct in-process).
2. `RemoteEnvironment` and `WorkerServer` over an in-memory TLS 1.3 stream
   (additionally exercising ephemeral keys, wrong-fingerprint rejection,
   classical-only downgrade rejection, empty `authorized_key` refusal, and
   mid-stream byte corruption).
3. A spawned `jp-worker` subprocess communicating over real OS pipes wrapped in
   TLS 1.3.

## Drawbacks

### Default mode trusts startup-channel integrity

Without `worker_key` pinning, a compromised runner plugin binary or an active
MITM on the runner startup channel can substitute its own key fingerprint.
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
every turn boots a fresh container with a new key, which trains users to bypass
key-mismatch errors.
Rejected.

### Host generates the worker private key

Generating the worker private key on the Host and passing it to the guest in
`init` exposes a private key over the startup channel, so passive log or channel
readers could impersonate the worker.
Rejected.

### Optional cleartext mode

Allowing `tls = false` on runners requires maintaining two framing paths and
lets a repository `.jp/config.toml` downgrade connection security.
Rejected.

## Non-Goals

- **Remote binary attestation:** Mutual TLS proves possession of the expected
  key, not hardware/TPM attestation of the guest OS or `jp-worker` binary.
- **Traffic-analysis padding:** Frame sizes and timing remain observable to the
  runner transport.
- **Frontend-to-Host network authentication:** Securing connections from a
  remote `jp` CLI client to `jp host` is delegated to the configured client
  transport (such as SSH).

## Risks and Open Questions

### `rustls` RFC 7250 raw public key wiring with ML-DSA-65

`rustls` 0.23.49+ includes both RFC 7250 raw public key support
(`ResolvesClientCert` / `ServerCertVerifier` with
`AlwaysResolvesClientRawPublicKeys`) and ML-DSA-65 signing in its `aws-lc-rs`
provider.
Phase 2 starts with a standalone handshake test combining both.
If `rustls` restricts raw public key SPKI parsing on ML-DSA OIDs, each peer
wraps the same ML-DSA-65 key in a minimal self-signed certificate verified
solely by SPKI SHA-256 digest.
That fallback keeps the user-visible `sha256:<hex>` fingerprint format
identical.

### Replacing a pinned worker machine

Because `worker_key` lives on the operator-owned `[runners.<name>]` destination
([RFD 160]) rather than inside pinned conversation configuration, replacing a
persistent VM requires neither editing historical conversations nor copying an
entire `credentials.json` file across machines (which could transfer unrelated
credentials).
The operator runs `jp-worker key` and `jp-worker authorize` on the replacement
VM and updates `[runners.<name>].worker_key` in user-global or user-workspace
config.
Changing `worker_key` invalidates any warm runner lease in the Host pool ([RFD
160]) and applies to existing and new conversations immediately.

## Implementation Plan

### Phase 1: Decouple `jp_credentials` and add key entries

Remove the `jp_config` dependency from `jp_credentials` by passing the data
directory from callers, add the `key` and `authorized_key` entry kinds ([RFD
156], including fail-closed reservation handling when an existing key entry is
unreadable), add ML-DSA-65 key generation and `sha256:<hex>` SPKI
fingerprinting, and add `jp host worker-key`.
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

Add `host_key` and `worker_key` to the [RFD 160] runner handshake, add
`--accept` and the key preamble line to `jp-worker`, add preamble forwarding to
`jp-runner-ssh`, and wrap every `RemoteEnvironment` connection in TLS 1.3.
Depends on Phase 2 and [RFD 160] Phases 2 and 3.
Mergeable independently.

### Phase 4: Optional pinning (`worker_key`, `jp-worker key`, `authorize`)

Add `[runners.<name>].worker_key` in `jp_config` ([RFD 160]), add `jp-worker
key` and `jp-worker authorize` (enforcing strict pinned-mode refusal when
`authorized_key` is empty), and document reported versus pinned trust and worker
credential isolation.
Depends on Phase 3.
Mergeable independently.

## References

- [RFD 159]: Workspace Execution Environment (`jp_environment` and `jp-worker`).
- [RFD 160]: Workspace Runners (`[runners]`, `plugins.runner`, and
  `jp-runner-ssh`).
- [RFD 075]: Tool Sandbox and Access Policy (OS-sandbox protection of worker
  credentials).
- [RFD 077]: Plugin Configuration and Trust Policy.
- [RFD 156]: Forward-Compatible Credential Store.
- [RFC 7250]: Using Raw Public Keys in Transport Layer Security (TLS).
- [FIPS 203] and [FIPS 204]: Module-Lattice-Based Key-Encapsulation (ML-KEM) and
  Digital Signature (ML-DSA) standards.
- [aws-lc-rs#1385]: Status of composite ML-DSA signature schemes.
- `T-28jmjdx` and `T-28jmmvf`: Post-quantum cryptography migration across JP.
- `crates/jp_credentials/src/store.rs`: Credential store path loading decoupled
  from `jp_config`.

[FIPS 203]: https://nvlpubs.nist.gov/nistpubs/fips/nist.fips.203.pdf
[FIPS 204]: https://nvlpubs.nist.gov/nistpubs/fips/nist.fips.204.pdf
[RFC 7250]: https://www.rfc-editor.org/rfc/rfc7250
[RFD 075]: 075-tool-sandbox-and-access-policy.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 156]: 156-forward-compatible-credential-store.md
[RFD 159]: 159-workspace-execution-environment.md
[RFD 160]: 160-workspace-runners.md
[aws-lc-rs#1385]: https://github.com/aws/aws-lc-rs/issues/1385


