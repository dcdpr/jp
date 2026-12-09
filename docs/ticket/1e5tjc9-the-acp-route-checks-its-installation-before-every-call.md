# The ACP route checks its installation before every call

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-11-05
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_cli
- **Label**: package=jp_llm
- **Label**: type=bug

On the Claude Code (ACP) route, the Anthropic provider calls `acp::inspect`
before every `model_details`, `models`, and query
(`crates/jp_llm/src/provider/anthropic.rs`, around lines 369, 440, 464, and
499).
`inspect` runs three checks one after another, each in its own process: the
adapter version, the `claude` version, and the login status
(`crates/jp_llm/src/provider/anthropic/acp.rs`, around line 321).
That cost lands even on turns that never use the route.
When the inquiry model differs from the assistant's, `run_turn_loop` builds the
inquiry backend at the start of every turn and calls `model_details` on it
(`crates/jp_cli/src/cmd/query/turn_loop.rs`, around line 1236), so a query that
asks no inquiry still pays for it.

A trace of `jp q -n hello world?` against a vLLM model, with
`anthropic/claude-haiku-4-5` as the inquiry model on a subscription, shows the
three processes taking 640 ms before the turn starts (02.377 to 03.015 in the
trace), each ending with `ACP child cleanup: No such process`.

## Fix

Two independent changes:

- Run `inspect` at most once per process for a given login directory, caching a
  success; a failure is not cached, so a fix to the installation takes effect on
  the next call.
- Build the inquiry backend's model details on first use rather than at turn
  start.

## Test

A counting fake for the ACP checks: two `model_details` calls and a query run
the three checks once in total.
A turn with a distinct inquiry model and no inquiry never calls the inquiry
provider's `model_details`.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-07T13:37:58Z

Reproduced on a one-shot query (`jp ... q -n -E -T -R -s ...`) with an OpenAI
assistant model and `anthropic/claude-haiku-5-5` as the inquiry model on a
subscription: `Fetching inquiry model details` to `Using dedicated model for
inquiries` took 668 ms, across three `ACP child cleanup: No such process` lines,
before the turn's request was sent.

The turn disabled every user tool (`-T`), so no tool could ask an inquiry.
With lazy initialization, a `-T` turn never builds the inquiry backend.

-----

- **From**: jp
- **Date**: 2026-12-08T20:07:11Z

Fixed together with the slow-startup work.

- `acp::inspect_login` goes through a process-wide `VerifiedLogins`
  (`acp/verified.rs`), keyed by login directory.
  A success stands for five minutes, so a long-running host still notices a
  lapsed login; a failure is never kept.
  Concurrent callers wait for the check already running.
  The memo is process-wide rather than per provider, because the turn, its
  inquiry backend, and the turn-summary task each build their own `Anthropic`
  instance.
- `build_inquiry_backend` is synchronous.
  A model other than the turn's own is looked up (`InquiryModel::deferred`) on
  the first inquiry that needs it, once per turn however many questions name
  it; a provider that cannot be constructed keeps its error until then.
  An inquiry whose model cannot be reached reports `InquiryError::ModelUnusable`
  (or the provider's error), and `conversation.inquiry.on_error` decides whether
  it is asked on the main model (`assistant`, the default) or fails the tool
  call (`fail`).
  A turn that asks no inquiry is unaffected either way.

The tests are `acp::verified::tests` (counting fake check: once per TTL,
failures retried, concurrent calls share one check),
`turn_loop::tests::inquiry_models_are_looked_up_on_first_use`, and
`inquiry::tests::fallback_tests`.
