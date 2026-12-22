# claude-agent-acp

`claude-agent-acp` is the [Agent Client Protocol] adapter for Claude Code.
JP sends Anthropic subscription requests (Claude Pro, Max, or Ultra) through it,
so they draw on the plan's allowance the way Claude Code does.
Claude Code signs in and stores the tokens; JP never reads them.

Requests billed to an API key don't need it.

## Install

JP is tested against a specific release of the adapter, which bundles its
matching Claude Code release, so you do not need to install Claude Code
separately.
Node.js 22 or later is required.

```sh
npm install --global @agentclientprotocol/claude-agent-acp@0.119.0
```

If npm is configured to omit optional dependencies, add `--include=optional`.

Check the result:

```sh
claude-agent-acp --version        # 0.119.0
claude-agent-acp --cli --version  # 2.1.353 (Claude Code)
```

JP is tested against Claude Code 2.1.354, the first release that serves Claude
Opus 5.6, which no published adapter release bundles yet.
With 2.1.353, JP works but reports the version difference, and Opus 5.6 is not
available.
To use Opus 5.6 now, build the adapter from
[agentclientprotocol/claude-agent-acp#1892], which updates Claude Code to
2.1.354:

```sh
git clone https://github.com/agentclientprotocol/claude-agent-acp
cd claude-agent-acp
git fetch origin pull/1892/head && git checkout FETCH_HEAD
npm ci && npm run build && npm pack
npm install --global ./agentclientprotocol-claude-agent-acp-*.tgz
```

### Not on PATH

If npm's global prefix requires root or is not on your `PATH`, install under
your home directory instead:

```sh
npm install --global --prefix "$HOME/.local" @agentclientprotocol/claude-agent-acp@0.119.0
export PATH="$HOME/.local/bin:$PATH"
```

In fish, use `fish_add_path "$HOME/.local/bin"` instead of the `export` line.

On Windows, npm installs `claude-agent-acp.cmd`; make sure its directory is on
`PATH`.

### Unsupported version

JP checks the adapter and bundled Claude Code versions before using the adapter.
Any other release still runs, and each turn opens with a notice naming it:

```text
WARN using unsupported claude-agent-acp version 0.110.0, see https://jp.computer/help/claude-agent-acp
```

Run the install command above to move to the tested release.

## Next

Sign in, which registers the login as `default`:

```sh
jp provider llm auth login anthropic
```

Then [select it in the `auth` chain].

[Agent Client Protocol]: https://agentclientprotocol.com
[agentclientprotocol/claude-agent-acp#1892]: https://github.com/agentclientprotocol/claude-agent-acp/pull/1892
[select it in the `auth` chain]: ./auth
