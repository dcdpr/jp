# Selecting credentials

A model provider's `auth` setting lists the credentials JP may use for it, in
the order it tries them.
It defaults to `["api_key"]`, so a subscription you sign in to is not used until
you add it.

## Entries

- `api_key`: the API key in the environment variable that `api_key_env` names
  (`ANTHROPIC_API_KEY` for Anthropic), billed per token.
- `api_key:<name>`: one of several keys `api_key_env` names.
- `sub:<name>`: the subscription registered by `jp provider llm auth login
  <provider> --name <name>`.
  `subscription:<name>` is the long form.
- `<name>`: whichever API key or subscription has that name.
- `sub`: for Anthropic, Claude Code's own login under `~/.claude`, not one
  registered with JP.

When an entry's credential is signed out or its allowance is used up, JP tries
the next one.
Put `api_key` after a subscription to continue on per-token billing once the
subscription's allowance is used up; leave it out to stop instead.
A missing or unsupported `claude-agent-acp` stops the request instead; see
[claude-agent-acp].

## Set the chain

In your user-global config file:

```sh
jp config set --user-global providers.llm.anthropic.auth=sub:default,api_key
```

This writes only the `auth` key, and keeps the file's comments and other
settings.
It creates the file when there is none.
Editing the file by hand works the same:

```toml
[providers.llm.anthropic]
auth = ["sub:default", "api_key"]
```

This sets the default for new conversations; an existing conversation keeps its
own ([conversation configuration]), so switch it with `--auth` as shown below.

For a single conversation, pass `--auth` to `jp query`:

```sh
jp query --auth=sub:default "Review this change."
```

The conversation keeps that choice for later turns, until another `--auth`
changes it.

## See what you have

```sh
jp provider llm auth list
```

Lists every API key the configuration names and every registered subscription,
with its state.

Anthropic subscriptions need the Claude Code adapter; see [claude-agent-acp].

[claude-agent-acp]: ./claude-agent-acp
[conversation configuration]: ../configuration#conversation-configuration
