# Selecting credentials

A model provider's `auth` setting lists the credentials JP can use, in priority
order.
It defaults to `["api_key"]`, so a subscription you sign in to is not used until
you add it to the list.

## Entries

- `api_key`: the API key in the environment variable named by `api_key_env`
  (`ANTHROPIC_API_KEY` for Anthropic), billed per token.
- `api_key:<name>`: a named API key configured under `api_key_env`.
- `sub:<name>`: a subscription registered with `jp provider llm auth login
  <provider> --name <name>`.
  `subscription:<name>` is the long form.
- `<name>`: whichever API key or subscription has that name.
- `sub`: for Anthropic, Claude Code's own login under `~/.claude` rather than a
  subscription registered with JP.

When an entry is signed out or its allowance is exhausted, JP falls back to the
next entry.
Put `api_key` after a subscription to fall back to per-token billing when the
subscription allowance is exhausted; omit it to stop with an error.
A missing or unsupported `claude-agent-acp` binary always stops the request
rather than falling back; see [claude-agent-acp].

## Set the chain

To set the chain in your user-global config file:

```sh
jp config set --user-global providers.llm.anthropic.auth=sub:default,api_key
```

This updates only the `auth` key, preserving existing comments and settings, and
creates the file if it does not exist.
You can also edit the file directly:

```toml
[providers.llm.anthropic]
auth = ["sub:default", "api_key"]
```

This sets the default for new conversations.
Existing conversations keep their stored [conversation configuration]; pass
`--auth` to switch one:

```sh
jp query --auth=sub:default "Review this change."
```

The conversation keeps that choice for later turns, until another `--auth`
changes it.

## List configured credentials

```sh
jp provider llm auth list
```

Lists every configured API key and registered subscription, along with its
status.

Anthropic subscriptions need the Claude Code adapter; see [claude-agent-acp].

[claude-agent-acp]: ./claude-agent-acp
[conversation configuration]: ../configuration#conversation-configuration
