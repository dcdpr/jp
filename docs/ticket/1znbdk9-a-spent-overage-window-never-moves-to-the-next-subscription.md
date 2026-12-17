# A spent overage window never moves to the next subscription

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=bug

Claude Code rejected a request with `rate_limit_type:
"seven_day_overage_included"`.
JP recorded a cooldown on the spent profile (`sub`) under that scope, but
`scope_covers` in `jp_credentials` strips `seven_day_` and reads
`overage_included` as a model family, which no model name contains.
The cooldown therefore covers no model.

`advance` still lands on the next entry (`sub2`) because the request remembers
what it tried, but `switch_persists` re-walks the chain from stored state alone,
lands on `sub` again, and the switch is refused ("Credential switch would not
survive a rebuilt request").
Every later invocation also picks `sub` first and hits the same limit.

The fallback for unrecognized scopes ("covers only models whose name contains
it") is right for a scope seen on a successful response, but a rejection proves
the credential cannot serve the rejected model, whatever the scope is called.

The window is not account-wide: Claude Code reports it when the Fable allowance
is spent, and the same login keeps serving other models ([gentle-shell#3669]).

- [x] Keep `seven_day_overage_included` out of the account-wide scopes in
      `scope_covers`
- [x] On a rejection whose scope does not cover the rejected model, record a
      cooldown that does
- [x] Test: a rejection with each scope switches to the next profile and the
      switch persists, and other models stay on the spent profile
- [x] A rejection on a request that names no model (a model listing) keeps the
      reported scope

[gentle-shell#3669]: https://github.com/Gentleman-Programming/gentle-shell/issues/3669
