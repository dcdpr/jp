# Apply max_retries to titles, summaries, and inquiries

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_llm
- **Label**: package=jp_task
- **Label**: type=bug

`assistant.request.max_retries` only affects the main query.
Title generation, turn summaries, compaction summaries, and tool inquiries build
their retry settings with `RetryConfig::default().with_max_response_bytes(...)`,
which always allows 3 retries.

Two things follow:

- Setting `max_retries` to `0` does not turn retries off for these requests, so
  they can still send further billed requests.
- `conversation.inquiry.assistant.request.max_retries` is accepted as a config
  key and has no effect.

The fixed limit is deliberate (#923): these requests run unattended, and a large
`max_retries` would keep one alive far longer than its caller expects.
That calls for an upper bound, not for ignoring the setting.

## Proposal

Background requests use the configured `max_retries`, capped at 3.
`0` turns retries off, `1` allows one, and the default of `5` still gives 3.

This covers every kind of retry `collect_with_retry` makes against that limit:
transient errors such as rate limits and timeouts, and the single resend after
an unusable response.

- [ ] Cap the configured value where `RetryConfig` is built from user config
- [ ] Pass it through for titles, turn summaries, and compaction summaries
- [ ] Use `conversation.inquiry.assistant.request.max_retries`, including
      per-question overrides, matching how `max_response_bytes` is resolved
- [ ] Document the cap on `max_retries` in
      `crates/jp_config/src/assistant/request.rs`
- [ ] Test that `0` sends a single request on each path

The backoff settings (`base_backoff_ms`, `max_backoff_secs`) are ignored on the
same paths.
Decide whether they should follow, or say in their documentation that they apply
to the main query only.

Raised in review on PR #1519 (comment 5024353740).
