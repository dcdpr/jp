# Bounded Tool Output

- **Status**: Done
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-09-30
- **Label**: tracking-rfd=115
- **Label**: type=tracking

Tracking ticket for [RFD 115].

## Implementation plan

- [x] **Add config types for size_threshold**: Introduces `SizeThreshold`
      (`"unlimited"` or `ByteSize`), adds `size_threshold` to
      `ToolsDefaultsConfig` and `ToolConfig` with the standard config trait
      impls, a resolver on `ToolConfigWithDefaults`, and a validator rejecting
      values below `"1KB"`.
      Pure config change with no behavior impact; mergeable on its own.
- [x] **Let the Record barrier carry replacement content**: Extends the Record
      barrier's reply to carry replacement content, has the execution service
      deliver it, and has the Host send it when a review is replaced.
      Covered by a service test (replacement delivered to the MCP caller) and an
      executor test (unattended call with a replaced review completes without a
      delivery mismatch); mergeable alone and a dependency for phases 3 and 4.
- [x] **Apply the configurable per-tool cap**: Adds `cap_review` and applies it
      where `execute_with_prompting` assembles `ExecutionResult::reviews`.
      Verified by two turn-loop integration tests (oversized result under
      `Unattended` and under `Edit`) asserting the persisted response is capped
      within threshold and the correct notice is printed; depends on phases 1
      and 2.
- [x] **Raise tool-local output caps**: Drops or raises `MAX_EXPANDED_BYTES` in
      `cargo_expand` so the new central `size_threshold` becomes the binding
      limit for that tool.
      Small change, only meaningful after phase 3 lands.
- [x] **Document the new behavior**: Corrects the `InlineResults` doc comment
      that incorrectly promises full delivery to the assistant, and documents
      `size_threshold` in `docs/configuration.md`.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-04T15:20:01Z

Phases 1–3 landed, with one design amendment recorded in RFD 115 ("Provider
Ceilings"):

- The per-response cap is the smaller of the tool's `size_threshold` and a
  provider-declared ceiling, `Provider::tool_response_ceiling(model)`.
  The Anthropic ACP flow returns 500,000 bytes, from the same constant it
  advertises as `anthropic/maxResultSizeChars`, so `size_threshold =
  "unlimited"` can no longer bring back Claude Code's file substitution.
  Other providers return `None`.
- The seam is `ToolCoordinator::finish` (the RFD named `execute_with_prompting`,
  which no longer exists).
  A phase ending in a restart is not capped.
- The Record barrier's reply is `Recorded::{Unchanged, Replaced(ToolResult)}`;
  the Host sends `Replaced` for any edited review.
- The `InlineResults` doc comment no longer promises unbounded delivery (part of
  phase 6); `docs/configuration.md` is still to do.

Still open: Claude Code documents no aggregate per-turn limit, so phase 4's 2 MB
batch ceiling is not ACP-derived.

-----

- **From**: jp
- **Date**: 2026-12-07T12:48:03Z

Phases 4–6 landed; closing.

- Batch ceiling: `cap_batch` in `cmd/query/tool/truncation.rs`, called from
  `commit_tool_responses`.
  Responses above a common level are truncated to it (the highest level at which
  the batch fits, markers included); smaller ones stay whole.
  Notice source: `batch limit`.
  RFD 115 now states the rule.
- `cargo_expand` no longer truncates its expansion;
  `.jp/mcp/tools/cargo/expand.toml` sets `size_threshold = "1MB"`.
- User docs: "Response Size" in `docs/features/tools.md` (phase 6 pointed at
  `docs/configuration.md`, which has no per-key reference; RFD updated).

The RFD's open item remains: Claude Code documents no aggregate per-turn limit
on ACP, so the 2 MB batch ceiling is a JP safeguard, not a Claude Code bound.

-----

- **From**: jp
- **Date**: 2026-12-07T13:10:49Z

The batch ceiling is removed (`cap_batch`, `MAX_TOOL_RESPONSE_BATCH_BYTES`, the
`batch limit` notice, and its tests).
RFD 115 now bounds each response on its own: the old phase 4 is gone, the
remaining phases are renumbered, and a combined per-cycle bound is listed under
Non-Goals and Alternatives as its own problem.
That problem depends on the model's context window rather than a fixed byte
count, so it needs its own RFD.

-----

- **From**: jp
- **Date**: 2026-12-07T13:28:41Z

The batch-ceiling checklist item is removed rather than checked: that phase was
dropped from RFD 115, and the combined per-cycle bound is filed as T-1z1jbg9.

`.jp/mcp/tools/cargo/expand.toml` does not set `size_threshold` after all: an
older `jp` rejects the unknown key (T-1j1mmpq), so `cargo_expand` uses the 256
KB default for now.

[RFD 115]: ../rfd/115-bounded-tool-output.md
