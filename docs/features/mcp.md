# Model Context Protocol

JP can use the tools of any [Model Context Protocol] server.
Configure the server under `providers.mcp.<server>`, then point tools at it with
`source = "mcp.<server>.<tool>"`.

## Local Servers

A `stdio` server is a command JP starts and talks to over its standard input and
output:

```toml
[providers.mcp.bookworm]
type = "stdio"
command = "bookworm"
arguments = ["serve"]
```

## Remote Servers

An `http` server is reached at a URL, over the Streamable HTTP transport:

```toml
[providers.mcp.moneybird]
type = "http"
url = "https://moneybird.com/mcp/v1/read_only"
bearer_token_env = "MONEYBIRD_MCP_TOKEN"
```

`bearer_token_env` names the environment variable holding the server's token,
which JP sends as `Authorization: Bearer <token>`.
The token itself stays out of configuration files, since a conversation stores
the configuration it was created with.
Leave `bearer_token_env` out for a server that needs no token.

The URL must use `https`.
Plain `http` is accepted only for a server on this machine (`localhost`,
`127.0.0.1`, or `[::1]`).
JP reaches a server on this machine directly, and any other server through the
proxy that `HTTPS_PROXY`, `HTTP_PROXY`, and `NO_PROXY` describe.
A redirect is followed only to the same scheme, host, and port; configure the
server's final URL if it redirects anywhere else.

JP does not sign in with OAuth.
For a server that offers only OAuth, run a bridge such as [`mcp-remote`] as a
`stdio` server.

A remote server is usually run by someone else, so JP sends it the tool call's
arguments and nothing more: none of the workspace paths or conversation IDs it
gives a local server.

## Both Kinds

- `optional = true` skips a server that fails to start or connect, together with
  its tools, instead of failing the query.
- `startup_timeout_secs` bounds how long the server has to answer the MCP
  handshake, and to list its tools.
  It defaults to `60`, and `0` waits indefinitely.

A server starts only when a query has one of its tools enabled.

## Tools

A tool from an MCP server takes its description and parameters from the server,
so a line per tool is enough:

```toml
[conversation.tools.moneybird_balance_sheet]
source = "mcp.moneybird.balance_sheet_report"
run = "allow"
```

See [Workspace Tools] for narrowing a server's parameters and the other tool
settings.

[Model Context Protocol]: https://modelcontextprotocol.io
[Workspace Tools]: ./tools.md
[`mcp-remote`]: https://www.npmjs.com/package/mcp-remote
