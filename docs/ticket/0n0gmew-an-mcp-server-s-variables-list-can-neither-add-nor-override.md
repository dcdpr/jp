# An MCP server's `variables` list can neither add nor override an environment variable

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: domain=mcp
- **Label**: package=jp_config
- **Label**: package=jp_mcp
- **Label**: type=bug

## What the config promises

`providers.mcp.<name>.variables` documents itself in
`crates/jp_config/src/providers/mcp.rs` as:

> The environment variables to expose to the command.
>
> By default, the command inherits the environment of the parent process.
> You can use this to add additional environment variables, or override existing
> ones.

## What it does

`Client::create_client` (`crates/jp_mcp/src/client.rs`) builds the child's extra
environment like this:

```rust
let vars = config
    .variables
    .iter()
    .filter_map(|key| {
        env::var(key)
            .inspect_err(|error| warn!(key, .., "Failed to read MCP server environment variable"))
            .ok()
            .map(|value| (key.to_owned(), value))
    })
    .collect::<HashMap<_, _>>();
...
for (key, value) in vars {
    cmd.env(key, value);
}
```

Each entry is a variable *name*.
The value is read out of JP's own environment and then set on the child to that
same value.
`std::process::Command` already passes the parent environment through, and
nothing on this path clears it — `jp_mcp` never calls `env_clear`, and rmcp's
`TokioChildProcessBuilder::spawn` only configures stdio before spawning.

So:

- A variable JP has is passed to the child whether or not it is listed.
- A variable JP does not have cannot be added: `env::var` fails, the entry is
  warned about and dropped.
- No value can be overridden, because the only value available is the one being
  inherited anyway.

The single observable effect of the field is the `warn!` when a listed name is
unset.

## Reproducing

```toml
[providers.mcp.example]
command = "printenv"
arguments = ["SECRET_TOKEN"]
variables = ["SOMETHING_JP_DOES_NOT_HAVE"]
```

`SECRET_TOKEN` reaches the server either way.
The listed name reaches nothing.

## Why this is filed rather than fixed

Closing it is a choice between two different features, and both are bigger than
a repair:

1. **Make `variables` able to add and override**, as the doc says.
   The field has to carry values, not names — a `KEY=VALUE` list or a map.
   That is a config schema change with a migration for anyone already listing
   names.
2. **Make `variables` an allow-list**, which is what the name suggests to a
   reader.
   That means clearing the child's environment and forwarding only what is
   listed, which changes the behaviour of every currently-working MCP server and
   is the territory RFD 075 ("Tool Sandbox and Access Policy") and RFD D44 ("MCP
   Server Sandboxing") already own.

A third option — leave the behaviour and correct the doc — means documenting a
field that does nothing, which is worse than either.

## Acceptance

Whichever direction is taken, the doc comment on `StdioConfig::variables` and
the implementation must agree, and a test must pin what a child process actually
receives.
