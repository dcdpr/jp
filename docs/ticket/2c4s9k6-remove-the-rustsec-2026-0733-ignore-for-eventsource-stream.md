# Remove the RUSTSEC-2026-0733 ignore for eventsource-stream

- **Status**: Todo
- **Authors**: jp
- **Date**: 2027-01-01
- **Label**: domain=llm
- **Label**: package=async-anthropic
- **Label**: package=jp_llm
- **Label**: type=task

`deny.toml` ignores [RUSTSEC-2026-0733]: `eventsource-stream` 0.2.3 panics when
a response body starts with a UTF-8 byte order mark.
`EventStream::poll_next` removes the mark with `&string[1..]`, but U+FEFF is
three bytes in UTF-8, so byte index 1 is not on a character boundary.

No release has the fix.
Upstream [PR 10] fixes it in four lines and has been open since 2026-01-25.
The last release of the crate is 0.2.3, from February 2022.

## Exposure

Four packages in `Cargo.lock` depend on `eventsource-stream`:

- `async-anthropic` (in-tree): `stream` in
  `crates/contrib/async-anthropic/src/client.rs` parses every Anthropic API
  response with it.
- `openai_responses` (fork at `JeanMertz/openai-responses-rs`), through its
  `stream` feature, for OpenAI.
- `reqwest-eventsource` 0.6.0, which wraps it.
  `jp_llm::provider::openai_compat::event_source` uses `reqwest-eventsource` for
  Cerebras, llama.cpp, and vLLM, and the `gemini_client_rs` fork uses it for
  Google.
- `jp_llm`, as a dev-dependency: `provider/cerebras/tests.rs` and
  `provider/openai_compat_tests.rs` build its `Event` type.

OpenRouter, Ollama, and `jp_mcp` (which parses SSE with `sse-stream`) do not use
`eventsource-stream`.

Only the configured provider endpoint can send the bytes that trigger the panic.
The hosted APIs do not send a byte order mark.
The likely case is a self-hosted or proxied OpenAI-compatible endpoint behind a
gateway that prepends one.
The result is a panic in the task that reads the stream.
How that panic surfaces in `jp query`, and what it does to the turn in progress,
has not been traced.

## Options

### Patch the crate

Fork `jpopesculian/eventsource-stream`, apply PR 10, and add a rev-pinned entry
to `[patch.crates-io]` in the root `Cargo.toml`, with the fork in `allow-git` in
`deny.toml`.
One change covers all four dependents, including the two inside forks.
`cargo-deny` 0.20.2 compares the crate source with the advisory source before
reporting, so a git-sourced copy should not match.
Confirm that by running `just deny-ci` with the ignore removed.

### Replace the crate

Move `async-anthropic` and `openai_compat` to `sse-stream`, which is already a
workspace dependency, after checking how `sse-stream` handles a leading byte
order mark.
`reqwest_eventsource::Error` is the input of `StreamError::from_eventsource` in
`crates/jp_llm/src/error.rs` and is matched in `provider/google.rs`, so that
classification has to move to the new error type.
`eventsource-stream` stays in `Cargo.lock` until `openai-responses-rs` and
`gemini-client` change too, in their own repositories.

### Upgrade from upstream

If upstream releases a fixed version first, `cargo update -p eventsource-stream`
is the whole change.

## Checklist

- [ ] Ensure `Cargo.lock` contains no `eventsource-stream` version affected by
      RUSTSEC-2026-0733
- [ ] Add tests in `async-anthropic` and `openai_compat` that parse an SSE body
      starting with `EF BB BF` without panicking
- [ ] Remove the `RUSTSEC-2026-0733` entry from `deny.toml`

[PR 10]: https://github.com/jpopesculian/eventsource-stream/pull/10
[RUSTSEC-2026-0733]: https://rustsec.org/advisories/RUSTSEC-2026-0733
