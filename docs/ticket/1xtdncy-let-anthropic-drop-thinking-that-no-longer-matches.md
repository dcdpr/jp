# Let Anthropic drop thinking that no longer matches

- **Status**: Done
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
of RFD D71 phase 1: both edit `crates/contrib/async-anthropic/src/types.rs`.

Claude models with preserved thinking check each replayed `thinking` block
against the `system`, `tools`, and messages that preceded it.
When the check fails, Fable 5.2, Mythos 5.2, and Mythos 5.1 reject the request,
and JP's repair (`anthropic/thinking_repair.rs`) removes the reasoning from the
conversation.
Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5 may answer instead, and the model
then reads reasoning about content that has since changed.

With the beta header `thinking-binding-controls-2026-08-01`, the request setting
`thinking.block_binding.prefix_mismatch_behavior = "drop_block"` makes each of
those models omit the failing blocks from that request and answer.
The stored conversation keeps the blocks, so a request that matches again sends
them.
The response lists each dropped block in `input_transformations`.

## Decided

- **`drop_block` in production, `error` in tests.** Every request with adaptive
  thinking to a model with preserved thinking sends `drop_block`.
  Recorded tests send `error`, so a test that changes an earlier part of a
  request fails with Anthropic's 400.
- **JP sends the header itself.** A request that carries `block_binding` adds
  `thinking-binding-controls-2026-08-01` to its own betas, as a fast-mode
  request does with its header.
  The header is not in `providers.llm.anthropic.beta_headers`, and no setting
  turns it off.
- **A dropped block is logged, not printed.** The notice stays for the repair of
  a rejected request.
- **The models** are the ones the Anthropic model override table flags as having
  preserved thinking: Fable 5.2, Fable 5.1, Opus 5.5, Sonnet 5.5, and Haiku 5.5.
  Mythos 5.2 and 5.1 are not in the table.

## Where

- `create_request` in `anthropic.rs` sets `ExtendedThinking::Adaptive` in three
  places.
  Each needs `block_binding`.
- `BetweenTools` and `Disabled` must not carry it: sending `block_binding` with
  thinking off is a 400 on every model.
  T-0q1k0j4 covers those requests.
- `create_request` adds the header to the betas of a request that carries
  `block_binding`.
  The client (`anthropic/http.rs`) merges them with `beta_headers`.
- `apply_service_tier` adds `fast-mode-2026-02-01` to one request with
  `builder.betas`.
  A fast-mode request has to carry both headers.
- The subscription route builds its request with `create_request` too
  (`acp/transcript.rs`).
  Claude Code sends that request, so it gets no `block_binding`.
- The doc comment of `beta_headers` is the user's documentation: it says that JP
  adds the headers its own requests depend on.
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

- [x] Add `block_binding` and `input_transformations` to the fork
- [x] Add the header to each request that carries `block_binding`, and rewrite
      the doc comment of `beta_headers`
- [x] Test that a request without `block_binding` gets no header, and that a
      fast-mode request carries both
- [x] Record a request with `speed: fast`
- [x] Send `drop_block` on adaptive requests to the flagged models, and let a
      test choose `error`
- [x] Log `input_transformations`
- [x] Record on Fable 5.2: a request after an edited earlier message is
      answered, and lists the dropped blocks
- [x] Record on Opus 5.5 or Sonnet 5.5 with `error`: the same edit draws the 400
- [x] Record a model switch from Fable 5.2 to Opus 5.5: the earlier thinking is
      listed as dropped

Sources:

- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
- https://platform.claude.com/docs/en/build-with-claude/preserved-thinking

## Comments

-----

- **From**: jp
- **Date**: 2026-12-08T17:46:18Z

Implemented and recorded on 2026-12-08.

The description above is rewritten to match.
It had put the header in the default of `beta_headers`, and named seven models.

- **The header is not configuration.** A default in `beta_headers` is replaced
  by any configured list (`FillDefaults`), and a conversation stores its list,
  so the header would have been missing for every user with a header of their
  own and for every existing conversation.
  Keeping the default under a configured list was built and taken out again: it
  made this the one list whose default survives being set.
  `create_request` now adds the header to each request that carries
  `block_binding`, so `beta_headers` keeps its empty default.
- **Five models carry the flag, not seven.** Claude Mythos 5.2 and 5.1 are not
  in the override table: every active entry needs the capabilities `/v1/models`
  reported, and the recorded listing has no Mythos model.
  They keep the repair of a rejected request.
- **Every recorded Anthropic test sends `error`**, through the API and
  subscription test routes.
  A test names `drop_block` to get the production setting.
- **`vec_with_strategy` preserves `strategy = "replace"` across later appends.**
  Found during implementation and kept as a general fix, though no longer needed
  by this ticket.
  `vec_with_strategy` previously returned a plain list when a later layer
  appended to a list with `strategy = "replace"`.
  It now returns `replace [a, b]` for `replace [a]` followed by `append [b]`.
  This holds for every list merged with `vec_with_strategy`: a `replace` inside
  an `extends` tree, followed by an append in the same tree, also replaces the
  layers below that tree.
  `map_with_strategy` and `string_with_strategy` still drop `replace` the same
  way.

What the recordings show:

- `drop_block` on Fable 5.2, after an edited earlier message: answered, with
  `thinking_dropped` / `prefix_binding_mismatch` for `messages.3.content.0`.
  The thinking before the edit is not listed.
- `error` on Opus 5.5, same edit: the 400, naming `messages.3.content.0`.
- Fable 5.2 to Opus 5.5 with `error`: answered, with `thinking_dropped` /
  `model_binding_mismatch` for `messages.1.content.0`.
  A block from another model draws no error under `error`.
- A `speed: fast` request on Fable 5.2 is accepted with both beta headers.
- Haiku 4.5 and Opus 5 accepted the header, with an empty
  `input_transformations`.
  That recording is not kept: the header no longer reaches a model without
  preserved thinking.

The `input_transformations` list on a `message_delta` after a mid-stream
fallback is never logged.
The provider ends a response at its `fallback` block, before that
`message_delta` arrives.
JP names no fallback models in its requests, deliberately: the user picks the
next model after a refusal.
No recording had a fallback, so where Anthropic puts the array in that event is
not verified; the fork reads it at the event's top level.
