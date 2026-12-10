# Remove the direct Anthropic subscription flow

- **Status**: Done
- **Kind**: Chore
- **Authors**: jp
- **Date**: 2026-10-28
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_llm
- **Label**: type=task

`providers.llm.anthropic.subscription_flow = "direct"` sends JP-stored Claude
Pro/Max OAuth tokens straight to the Messages API.
Anthropic does not sanction that use, and RFD 110 already made the Claude Code
(ACP) route the default.
Remove the direct flow.
Anyone who still wants it can ship it as an unofficial plugin once providers are
pluggable.

## Scope

- `jp_config`: the `subscription_flow` setting and `SubscriptionFlow`
  (`providers/llm/anthropic.rs`), their tests, and the config schema snapshots.
- `jp_llm`: the `SubscriptionFlow::Direct` arms of credential resolution
  (`provider/anthropic/resolve.rs`), the Claude Code identity line and its
  override (`CLAUDE_CODE_IDENTITY_LINE`, `IDENTITY_LINE_OVERRIDE` in
  `provider/anthropic.rs`), and `provider/anthropic/oauth.rs` if nothing on the
  ACP path uses it.
- `jp_cli`: `--direct` and the direct `--setup-token` path of `jp provider llm
  auth login` (`cmd/provider.rs`).

## To decide while doing it

- Stored conversations and config files that set `subscription_flow = "direct"`
  lose the field on load, so their `subscription` entries resolve through Claude
  Code instead.
  Warn when the field is dropped rather than switching routes silently.
- JP-stored Anthropic OAuth credentials become unused: leave them, or remove
  them on `jp provider llm auth logout`.
- RFD 110 describes `direct` as an explicit option; add a note to it.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-26T13:56:17Z

Done.
How the three open questions were settled:

- **Dropped field.** A config file that sets `subscription_flow` fails to load
  with `unknown field`, so it is never dropped silently.
  A stored conversation loses it through `jp_conversation::compat` (pinned by
  `a_stored_subscription_flow_is_dropped_and_the_chain_kept`).
  The route switch itself is surfaced where it happens, in the resolver: a chain
  entry naming a JP-stored token fails with `ResolveError::StoredToken` (no
  fallback to `api_key`), and any subscription request reports each stored token
  it finds as a notice.
  That covers the bare-`subscription` case, which used to mean "the sole stored
  token" and now means Claude Code's inherited login.
- **Stored OAuth credentials.** Left in place.
  `jp provider llm auth logout anthropic --name <name>` already removes a
  non-runtime profile; both the error and the notice name that command.
- **RFD 110.** Note added at the top of "Flow selection and migration".

Also removed: `provider/anthropic/oauth.rs` (only the direct flow refreshed
tokens), the bootstrap identity lookup in `auth.rs`, the Anthropic subscription
test route and its 40 cassettes.
`Credential::Bearer` stays, since OpenAI's ChatGPT route uses it.
Because every subscription entry now opens the credential store (to find
leftover tokens), a malformed store also fails a bare-`subscription` chain.
T-1ngnv8p's description is updated for the missing ACP test route.

-----

- **From**: jp
- **Date**: 2026-11-26T15:04:15Z
- **Re**: #1

Follow-up: no conversation or user ever had Anthropic tokens stored through
`--direct --setup-token`, so the stored-token handling is removed again:
`ResolveError::StoredToken`, the leftover-token notices, and counting token
profiles as subscriptions in `classify`.
A named entry for such a profile would fall to the existing "no Claude Code
login directory" error.
A bare `subscription` entry no longer opens the credential store.
The compat test now uses `"acp"`, the value every conversation created since RFD
110 actually stored.
