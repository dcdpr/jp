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

OpenAI documents plan usage for open-source local apps under [Sign in with
ChatGPT].
Apps register their own OAuth client and send the access token to the public
`POST https://api.openai.com/v1/responses`.
OpenAI advises against pointing third-party apps at `backend-api`.

The documented route differs from the Codex route in several areas (see [preview
limitations] and [errors]):

- **Login.** First sign-in uses `client_id=dynamic_agent_client`,
  `agent_name_hint`, and a persisted `ext_agent_host_id`, with a `127.0.0.1`
  loopback callback and scopes `openid profile email offline_access
  resource.invoke chatgpt.tokens.use.direct` (identity plus plan use; a token
  without `chatgpt.tokens.use.direct` does not authorize plan usage).
  The issued `oaiapp_…` client ID is bound to one user and the workspace chosen
  at registration and is reused for token refresh, so credentials must be stored
  per user and workspace rather than per email.
- **Requests.** `store: false` and `stream: true` are required.
  Unsupported parameters and inputs include `max_output_tokens`, `temperature`,
  `top_p`, `truncation`, `metadata`, `user`, `prompt_cache_retention`,
  `previous_response_id`, system-role items, and audio or video input.
  `prompt_cache_options` is not listed as unsupported.
- **Tools.** Function tools go in namespaces or `additional_tools` input items,
  not top-level `tools`.
  The `openai_responses` fork would need both.
- **Models.** `GET /v1/models` with the same token lists the models available to
  the account (`visibility: "list"`), which replaces the hardcoded
  `subscription` flags in the catalog.
- **Errors.** Plan errors carry `subscription_sharing_*` codes
  (`usage_limit_exceeded` 429, `unsupported_capability` 400 with `error.param`,
  `user_not_eligible` 403).
  Admission failures can return a bare `{"detail": …}` body.
  OpenAI never switches billing on its own.
- **Limits.** Usage is shared with other apps on a Plus plan.
  The `x-codex-*` headers and reset-credit redemption belong to the Codex host
  and likely do not carry over.

An RFD needs to decide whether to replace the Codex route or run both alongside
each other, and how to migrate existing stored subscription credentials.

[Sign in with ChatGPT]: https://developers.openai.com/siwc/token-sharing-open-source
[errors]: https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery
[preview limitations]: https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations
