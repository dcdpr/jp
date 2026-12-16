# claude-agent-acp

`claude-agent-acp` is the [Agent Client Protocol] adapter for Claude Code.
JP sends Anthropic subscription requests (Claude Pro, Max, or Ultra) through it,
so they draw on the plan's allowance the way Claude Code does.
Claude Code signs in and stores the tokens; JP never reads them.

Requests billed to an API key don't need it.

## Install

JP requires a specific release of the adapter, which bundles its matching Claude
Code release, so you do not need to install Claude Code separately.
Node.js 22 or later is required.

```sh
npm install --global @agentclientprotocol/claude-agent-acp@0.102.0
```

If npm is configured to omit optional dependencies, add `--include=optional`.

Check the result:

```sh
claude-agent-acp --version        # 0.102.0
claude-agent-acp --cli --version  # 2.1.321 (Claude Code)
```

### Not on PATH

If npm's global prefix requires root or is not on your `PATH`, install under
your home directory instead:

```sh
npm install --global --prefix "$HOME/.local" @agentclientprotocol/claude-agent-acp@0.102.0
export PATH="$HOME/.local/bin:$PATH"
```

In fish, use `fish_add_path "$HOME/.local/bin"` instead of the `export` line.

On Windows, npm installs `claude-agent-acp.cmd`; make sure its directory is on
`PATH`.

### Unsupported version

JP verifies both the adapter and bundled Claude Code versions before using the
adapter, and rejects any other release.
Run the install command above to replace an unsupported version.

## Next

Sign in, which registers the login as `default`:

```sh
jp provider llm auth login anthropic
```

Then [select it in the `auth` chain].

[Agent Client Protocol]: https://agentclientprotocol.com
[select it in the `auth` chain]: ./auth
