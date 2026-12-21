# Assert reported input_transformations in the continued test

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=152
- **Label**: type=follow-up

`test_continued_response_keeps_later_requests_valid`
(`crates/jp_llm/src/provider/anthropic/tests.rs`) ends with:

```rust
assert_eq!(recorded_input_transformations(name), vec![vec![]; 4]);
```

`recorded_input_transformations` turns a response without the list into an empty
list, so the assertion passes whether the API reported nothing dropped or did
not report at all.
`reported_input_transformations` keeps the difference, and
`test_restarted_response_keeps_later_requests_valid` already uses it.

The cassette holds `"input_transformations":[]` in all four responses (read on
2026-12-21), so the change needs no new recording.

- [ ] Assert `reported_input_transformations(name) == vec![Some(vec![]); 4]`

Raised in review of #1496.
