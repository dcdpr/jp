# Move OpenAI subscriptions to Sign in with ChatGPT

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=llm
- **Label**: llm-provider=openai
- **Label**: package=jp_llm
- **Label**: type=pre-rfd

JP's ChatGPT subscription route impersonates Codex: it logs in with Codex's
OAuth client, sends `originator: codex`, and posts to
`chatgpt.com/backend-api/codex/responses`.
That host is undocumented, and JP finds out what it rejects one `400` at a time
(`prompt_cache_breakpoint`, then `prompt_cache_options` on GPT-6.3 Astra).

OpenAI now documents plan usage for open-source local apps: [Sign in with
ChatGPT].
The app registers its own OAuth client and sends the access token to the public
`POST https://api.openai.com/v1/responses`.
OpenAI says not to point third-party apps at `backend-api`.

What the documented route changes, from the [preview limitations] and [errors]
pages:

- **Login.** First sign-in uses `client_id=dynamic_agent_client`,
  `agent_name_hint`, and a persisted `ext_agent_host_id`, with a `127.0.0.1`
  loopback callback and scopes `openid profile email offline_access
  resource.invoke chatgpt.tokens.use.direct` (identity plus plan use; a token
  without `chatgpt.tokens.use.direct` does not authorize plan usage).
  The issued `oaiapp_…` client ID is bound to one user and the workspace chosen
  at registration, so credentials are stored per user and workspace, not per
  email, and reused for refresh.
- **Requests.** `store: false` and `stream: true` are required.
  Unsupported: `max_output_tokens`, `temperature`, `top_p`, `truncation`,
  `metadata`, `user`, `prompt_cache_retention`, `previous_response_id`,
  system-role items, audio and video input.
  `prompt_cache_options` is not on the list.
- **Tools.** Function tools go in namespaces or `additional_tools` input items,
  not top-level `tools`.
  The `openai_responses` fork would need both.
- **Models.** `GET /v1/models` with the same token lists the account's models
  (`visibility: "list"`), which replaces the hardcoded `subscription` flags in
  the catalog.
- **Errors.** Plan errors carry `subscription_sharing_*` codes
  (`usage_limit_exceeded` 429, `unsupported_capability` 400 with `error.param`,
  `user_not_eligible` 403).
  Admission failures can be a bare `{"detail": …}` body.
  OpenAI never switches billing on its own.
- **Limits.** Usage is shared with other apps on a Plus plan.
  The `x-codex-*` headers and reset-credit redemption belong to the Codex host
  and likely do not carry over.

The decision to make: whether to replace the Codex route, run both, and how
existing stored subscription credentials migrate.

[Sign in with ChatGPT]: https://developers.openai.com/siwc/token-sharing-open-source
[errors]: https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery
[preview limitations]: https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations
