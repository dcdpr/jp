# Personal Data in Tests and Examples

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-11-27
- **Parent**: W-0e0va0y
- **Label**: domain=tooling
- **Summary**: Tests, fixtures, recordings, and documentation examples use
  fictional Simpsons characters, never a contributor's real paths, names, or
  accounts.

Everything committed is public: tests, fixtures, recorded cassettes, snapshots,
and the examples in RFDs, wiki pages, tool descriptions, and doc comments.
None of it names a real person or machine.
That covers home directories and other absolute paths, user names, real names,
email addresses, account and organization IDs, host names, and credentials.

An example written by a contributor or by an LLM working on their machine picks
up that machine's details easily: a path copied from a terminal, the email a
login reported, a directory layout.
Use the fictional values below instead.

## Fictional people

The fictional people are Simpsons characters.
`bartsimpson` is the default; use another character only when a test or example
needs more than one person.

| Person                 | User name     | macOS home           | Linux home          | Email                |
| ---------------------- | ------------- | -------------------- | ------------------- | -------------------- |
| Bart Simpson (default) | `bartsimpson` | `/Users/bartsimpson` | `/home/bartsimpson` | `bart@example.com`   |
| Homer Simpson          | `homer`       | `/Users/homer`       | `/home/homer`       | `homer@example.com`  |
| Marge Simpson          | `marge`       | `/Users/marge`       | `/home/marge`       | `marge@example.com`  |
| Lisa Simpson           | `lisa`        | `/Users/lisa`        | `/home/lisa`        | `lisa@example.com`   |
| Maggie Simpson         | `maggie`      | `/Users/maggie`      | `/home/maggie`      | `maggie@example.com` |

On Windows the home is `C:\Users\bartsimpson`.
A test that needs a user name sharing the default's prefix, to check that
matching stops at a path component, uses `bartsimpson2`.

Other values:

- **Domains**: `example.com` and `example.org`, which are reserved for
  documentation and never resolve to anyone.
- **Identifiers**: fixed values such as `11111111-1111-1111-1111-111111111111`,
  never one copied from a real account.
- **Credentials**: values that read as fake, such as `sk-ant-secret` or
  `test-token`.
- **Project paths**: `~/Projects/jp` under the fictional home, not the layout of
  your own checkout or worktree.

Authorship metadata is attribution, not example data: the `Authors` field of an
RFD or ticket, `authors` in a `Cargo.toml`, and the supply-chain audits name the
real author.

## Recorded fixtures

A recording captures the remote response, which can include local machine
details even when the request did not.
A llama.cpp model listing reports the absolute paths of its model files, and
Claude Code tells the model its working directory, which the model repeats.

The recorders keep that out of the fixtures:

- **HTTP cassettes**: `Vcr` replaces the home directory with `~` and the
  per-user temporary directory with `[temp]` in every recorded response body
  ([`redact_paths`] in `jp_test`).
  Request bodies are kept as sent, since replay matches on them.
- **Claude Code (ACP) recordings**: requests run from `/tmp/jp-agent-recording`
  (`C:\Users\Public\jp-agent-recording` on Windows), the same path on every
  machine, and the cassette writer redacts the account email, organization,
  working directory, and login directories (`SENSITIVE` in [`cassette.rs`]).
- **The shared provider suite** runs [`assert_no_private_paths`] after every
  recording, and fails the recording when a fixture still names the home or
  per-user temporary directory, written raw or JSON-escaped.

When that check fails, find where the path entered the recording, eliminate it
at the source or extend redaction, and record again.
Don't edit a streamed recording by hand: a path arrives split across chunks, and
the edited cassette no longer replays.
Read a new recording's diff before committing it either way.

[`assert_no_private_paths`]: ../../crates/jp_llm/src/lib/test_support.rs
[`cassette.rs`]: ../../crates/jp_llm/src/provider/anthropic/acp/cassette.rs
[`redact_paths`]: ../../crates/jp_test/src/lib.rs
