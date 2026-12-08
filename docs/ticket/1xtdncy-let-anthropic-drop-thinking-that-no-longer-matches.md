# Let Anthropic drop thinking that no longer matches

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-05
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=enhancement
- **Parent**: T-1xt7t6v

**Starts**: now.
Needs nothing else.

**Not at the same time as** other work in `anthropic.rs`, or as the fork change
of RFD D31 phase 1: both edit `crates/contrib/async-anthropic/src/types.rs`.

Claude models with preserved thinking check each replayed `thinking` block
against the `system`, `tools`, and messages that preceded it.
When the check fails, Fable 5.2, Mythos 5.2, and Mythos 5.1 reject the request,
and JP's repair (`anthropic/thinking_repair.rs`) removes the reasoning from the
conversation.
Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5 may answer instead, and the model
then reads reasoning about content that has since changed.

With the beta header `thinking-binding-controls-2026-08-01`, the request setting
`thinking.block_binding.prefix_mismatch_behavior = "drop_block"` makes each of
those models leave the failing blocks out of that request and answer.
The stored conversation keeps the blocks, so a request that matches again sends
them.
The response lists each dropped block in `input_transformations`.

## Decided

- **`drop_block` in production, `error` in tests.** Every request with adaptive
  thinking to a model with preserved thinking sends `drop_block`.
  Recorded tests send `error`, so a test that changes an earlier part of a
  request fails with Anthropic's 400.
- **The header is in the default of `providers.llm.anthropic.beta_headers`.** JP
  sends `block_binding` only when the list holds the header, the way
  `BetaFeatures` gates the other beta features.
  A list set in a config file is added to the default (`vec_with_strategy`
  appends), so a user's own headers keep it.
  A list with `strategy = "replace"` drops it, and JP then sends no
  `block_binding`.
- **A dropped block is logged, not printed.** The notice stays for the repair of
  a rejected request.
- **The models** are the seven with preserved thinking, by a flag in the
  Anthropic model override table.

## Where

- `create_request` in `anthropic.rs` sets `ExtendedThinking::Adaptive` in three
  places.
  Each needs `block_binding`.
- `BetweenTools` and `Disabled` must not carry it: sending `block_binding` with
  thinking off is a 400 on every model.
  T-0q1k0j4 covers those requests.
- `beta_headers` is sent by the client (`anthropic/http.rs`), with every request
  and for every model.
  If a model without preserved thinking refuses the header, send it per request
  to the seven models instead, as `apply_service_tier` does for fast mode.
- `apply_service_tier` adds `fast-mode-2026-02-01` to one request with
  `builder.betas`.
  A fast-mode request has to carry both headers.
- The subscription route builds its request with `create_request` too, from the
  same list (`acp/transcript.rs`).
  Claude Code sends that request, so it gets no `block_binding`.
- The field's doc comment is the user's documentation: it names the default
  headers, what each turns on, and how to drop one.
- The `async-anthropic` fork has neither `block_binding` on
  `ExtendedThinking::Adaptive` nor `input_transformations` on `MessageStart`.
- `map_event` ignores `MessageStart`.
  The array arrives there when streaming; after a mid-stream fallback, the final
  `message_delta` carries the one that counts.

## Logging

- Every entry at `debug`, with its type, reason, and path.
- An unknown `type` or `reason` is logged and never an error, as Anthropic's
  docs advise.

## Work

- [ ] Add `block_binding` and `input_transformations` to the fork
- [ ] Add the header to the default of `beta_headers`, and rewrite the field's
      doc comment
- [ ] Test that a list from a config file keeps the default, and that `strategy
      = "replace"` drops it
- [ ] Record a request with the header to a model without preserved thinking,
      and one with `speed: fast`
- [ ] Send `drop_block` on adaptive requests to the seven models, and let a test
      choose `error`
- [ ] Log `input_transformations`
- [ ] Record on Fable 5.2: a request after an edited earlier message is
      answered, and lists the dropped blocks
- [ ] Record on Opus 5.5 or Sonnet 5.5 with `error`: the same edit draws the 400
- [ ] Record a model switch from Fable 5.2 to Opus 5.5: the earlier thinking is
      listed as dropped

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking
