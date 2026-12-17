# llama.cpp fixtures carry the recorder's home paths

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-26
- **Label**: domain=tooling
- **Label**: llm-provider=llamacpp
- **Label**: package=jp_llm
- **Label**: type=bug

`tests/fixtures/llamacpp/test_model_details.yml`, `test_models.yml`, and
`test_unknown_model_details.yml` record llama.cpp's `/models` response as-is, so
they carry the recording machine's absolute paths: the llama binary
(`~/.llama-app/llama`), Hugging Face cache paths for each model and projector,
and the `preset` text that repeats them.

Redact the paths when the cassette is written (the response's `path`,
`model_path`, `args`, and `preset` fields), and re-record.

Found while adding a home-directory check to the agent route's recordings
(`assert_no_home_directory` in `crates/jp_llm/src/test.rs`).
That check runs only for agent routes; extend it to HTTP cassettes once these
are clean.

- [x] Redact absolute paths from llama.cpp model listings at record time
- [ ] Re-record the three fixtures
- [x] Run `assert_no_home_directory` for HTTP cassettes too

## Comments

-----

- **From**: jp
- **Date**: 2026-11-27T15:07:04Z

Done without re-recording.
`Vcr` now replaces the home directory with `~` and the per-user temp directory
with `[temp]` in every response body it writes (`jp_test::redact_paths`, applied
in `modify_fixture`); request bodies are left alone because replay matches on
them.
The three llama.cpp cassettes were redacted in place with the same substitution
(`/Users/<name>` → `~`), which is what a re-record would now write, and their
replays still pass.
The guard (renamed `assert_no_private_paths`) runs after every recording in the
shared suite, HTTP and agent routes alike, and also rejects the per-user temp
directory.
