# RFD D31: Generating MCP Server and Tool Config

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-01

## Summary

This RFD adds `jp provider mcp generate server` and `jp provider mcp generate
tools`, which connect to an MCP server and print the configuration for it and
its tools to stdout.
The user reviews the output and saves it to whichever config file they choose.

## Motivation

Using a third-party MCP server takes three steps today, and JP helps with none
of them:

1. Writing the `[providers.mcp.<server>]` entry.
2. Finding out which tools the server has.
   JP has no command for this, so the user runs `curl` against the server or
   installs a separate MCP client.
3. Writing one `[conversation.tools.<name>]` entry per tool, each with a
   `source` and a `run` mode.

Moneybird's server has 70 tools.
Writing 70 entries by hand, and deciding for each one whether it can run without
asking, takes long enough that users either give up or enable everything with
`run = "allow"`.

The server already knows the answers.
`tools/list` returns every tool's name and description, and most servers
annotate each tool with `readOnlyHint`.
JP can turn that into the configuration the user would have written.

## Design

### Overview

```fish
jp provider mcp generate server moneybird \
    --url https://moneybird.com/mcp/v1/read_only \
    --bearer-token-env MONEYBIRD_MCP_TOKEN \
    > ~/.config/jp/moneybird.generated.toml
```

The user-global layer loads only `config.{ext}`, so the user's `config.toml`
extends the generated file before the second command can find the server:

```toml
# ~/.config/jp/config.toml
extends = ["moneybird.generated.toml"]
```

```fish
jp provider mcp generate tools moneybird --run auto \
    >> ~/.config/jp/moneybird.generated.toml
```

Both commands connect to the server and complete the MCP handshake.
They print configuration to stdout and progress and warnings to stderr, so a
redirect captures only the configuration ([RFD 048]).
Neither command writes a file.

`jp provider` has one subcommand group, `llm`.
This RFD adds `mcp` beside it, and updates the help text of `jp provider`, which
mentions only credentials and model providers.

### `generate server`

```text
jp provider mcp generate server <NAME> --url <URL> [--bearer-token-env <VAR>] [--optional]
jp provider mcp generate server <NAME> [--optional] -- <COMMAND> [ARGS...]
```

`--url` produces a `type = "http"` entry, and a trailing `-- <COMMAND>` a `type
= "stdio"` entry.
Exactly one of the two is required.

```toml
[providers.mcp.moneybird]
type = "http"
url = "https://moneybird.com/mcp/v1/read_only"
bearer_token_env = "MONEYBIRD_MCP_TOKEN"
```

The command connects before it prints anything, and exits non-zero without
output if the handshake fails.
An entry that cannot connect is not worth saving, and the failure is easier to
read here than as a startup error in a later query.
On success it reports the server's name and tool count on stderr.

There is no `--bearer-token` flag.
The command reads the token from the variable `--bearer-token-env` names, and
the output holds only the variable's name.

### `generate tools`

```text
jp provider mcp generate tools <NAME> [CONNECTION] [OPTIONS]
```

`<NAME>` is the server name used in each tool's `source`.
Without connection flags, the command connects using the `providers.mcp.<NAME>`
entry from the workspace's configuration (config files and environment, not a
conversation's stored config).
With them, it uses the flags `generate server` takes, so the user can see a
server's tools before configuring it.

Each tool becomes one table, sorted by tool name, with the first line of the
server's description as a comment.
With `--run auto`:

```toml
# Get the balance sheet report for the administration showing the financial ...
[conversation.tools.moneybird_balance_sheet_report]
source = "mcp.moneybird.balance_sheet_report"
enable = false
run = "allow"

# Create a sales invoice with the parameters defined in the request body.
[conversation.tools.moneybird_create_invoice]
source = "mcp.moneybird.create_invoice"
enable = false
run = "ask"
```

The output holds no `parameters`, `summary`, or `description`.
JP fetches those from the server on every query, so a copy would only go stale.

Sorting by name keeps the output stable between runs, so regenerating and
diffing shows exactly which tools the server added or removed.

| Option              | Default   | Effect                                                                               |
| ------------------- | --------- | ------------------------------------------------------------------------------------ |
| `--prefix <PREFIX>` | `<NAME>_` | Prepended to each tool's name. `--prefix ''` keeps the server's names.               |
| `--run <MODE>`      | `ask`     | `auto`, or any `run` value (`ask`, `allow`, `edit`, `skip`) to set it on every tool. |
| `--enable`          | off       | Emit `enable = true` instead of `enable = false`.                                    |
| `--include <GLOB>`  | all tools | Only tools whose server name matches. Repeatable.                                    |
| `--exclude <GLOB>`  | none      | Drop tools whose server name matches. Repeatable, applied after `--include`.         |
| `--read-only`       | off       | Only tools the server annotates `readOnlyHint: true`.                                |
| `--group <GROUP>`   | none      | Make every tool a member of `GROUP` (see [Tool Groups](#tool-groups)).               |

Globs match the server's tool names, before the prefix, and support `*` and `?`.

#### `--run auto`

`--run auto` is the opt-in for a server the user trusts.
It sets `run = "allow"` for a tool the server annotates `readOnlyHint: true`,
and `run = "ask"` for every other tool, including one with no annotations.
It decides nothing at query time: the annotation only picks the value written to
the file.

The MCP specification says clients MUST consider annotations untrusted unless
they come from trusted servers, so `auto` is not the default.
A server that marks a write tool read-only gets that tool `run = "allow"`, and
once the user enables it, it runs without asking.
The generated file is the only place to catch that, and output appended with
`>>` reaches the config without anyone reading it.

#### Disabled by default

Generated tools are `enable = false`.
A file of enabled tools placed in user-global config would start the server on
every query and send every tool's schema to the model.
Disabled tools are turned on per query with `--tool`, per conversation with
`--cfg`, or by group.

#### Tool names

Model providers restrict tool names; Anthropic and OpenAI accept
`^[a-zA-Z0-9_-]{1,64}$`.
The command warns on stderr about a generated name outside that pattern, for
example when a long prefix pushes it past 64 characters.
It still emits the tool, since only the user can pick a better name.

### Output Formats

`--config-format toml|json|yaml` selects the format, defaulting to `toml`.
Only TOML carries the description comments.

The flag is not named `--format`: JP's global `--format`/`-F` controls how a
command renders its own output, and this command's output is a configuration
file, whatever `-F` says.

### Regenerating

Tool configuration merges field by field across config layers, so the
recommended setup keeps the generated file unedited and puts changes in a file
loaded after it:

```toml
# ~/.config/jp/config.toml
extends = ["moneybird.generated.toml"]

[conversation.tools.moneybird_create_invoice]
run = "edit"
```

An `extends` entry loads before the file that names it, so the changes in
`config.toml` win.
Rerunning both commands into `moneybird.generated.toml` then picks up new tools
without losing them.

### Tool Groups

`--group <GROUP>` uses the tool groups of [RFD 055].
It emits the group definition and adds the group to each tool's `groups`:

```toml
[conversation.tools.groups]
moneybird = {}

[conversation.tools.moneybird_balance_sheet_report]
source = "mcp.moneybird.balance_sheet_report"
enable = false
run = "allow"
groups = ["moneybird"]
```

Together with `enable = false`, `jp query --tool moneybird` turns on the whole
server for one query.
Until [RFD 055] is implemented, the command rejects `--group`.

### Internals

The commands live in `jp_cli::cmd::provider`.
Connecting uses `jp_mcp::Client`, which gains a `list_tools(server)` method;
`get_tool` already lists the server's tools and keeps one.
`generate tools` with connection flags builds a temporary `McpProviderConfig`
from them, so both paths share one connection code path.

Output is built as a `PartialAppConfig` and serialized, which guarantees it
parses as JP configuration.
The TOML comments are inserted with `toml_edit` after serializing.

## Drawbacks

- **More CLI surface.** Two subcommands and about ten flags to document and keep
  working.
- **Read tools ask by default.** Every generated tool starts at `run = "ask"`,
  so a user who trusts a server's annotations passes `--run auto` to skip
  approving each read.
- **Appending formats other than TOML breaks.** Two TOML documents concatenate
  into a valid one; two JSON objects do not.
  JSON and YAML users write the server and the tools to separate files.

## Alternatives

**Wildcard tool sources**, such as `source = "mcp.moneybird.*"` on a
`moneybird_*` entry.
The server would decide at query time which tools the model gets, so a tool the
server adds later joins existing conversations with the wildcard's `run` mode.
JP would also have to start the server to learn tool names for `--tool`,
`--no-tool`, and prompts, which it does without a server today.
And a conversation would pin a pattern instead of a list of tools, so its tools
could change after it was created.

**`jp tool import --mcp <server>`**, which writes `.jp/mcp/tools/<tool>.toml`
itself.
Writing files means choosing a location for the user, handling existing files,
and writing into the repository by default, when a third-party server's
configuration usually belongs in user config.
It also required the server to be configured already.

**Editing config files in place**, as `jp config set` does.
This needs format-preserving edits of the user's files (D02, Lossless Config
Editing), and stdout already lets the user pick the file and the layer.

**An interactive tool picker.** `--include`, `--exclude`, and `--read-only`
cover selection without a prompt, and work in scripts.
A picker can be added later on top of them.

## Non-Goals

- **OAuth.** Servers that need OAuth are reached through a stdio bridge such as
  `mcp-remote`, which `generate server -- npx mcp-remote <url>` supports.
- **Keeping generated config up to date.** Regenerating is a manual step.
- **Generating parameter overrides.** The server's schema is used as-is.
- **Listing tools for reading.** A human-readable `jp provider mcp tools
  <server>` listing is useful, but is not configuration and is left out of this
  RFD.

## Risks and Open Questions

- **Servers that list tools differently per credential.** Moneybird's
  `read_only` endpoint lists its `create_*` and `update_*` tools, which
  presumably fail there.
  The command cannot detect this.
  `--read-only` is the workaround.
- **Should `auto` also read `destructiveHint`?** A tool that is neither
  read-only nor destructive still gets `ask`.
  A finer mapping, such as `edit` for destructive tools, may be worth it once
  there is experience with real servers.
- **`toml_edit` comment placement.** Inserting comments into serialized output
  needs to be checked for keys that need quoting and for tables `toml_edit`
  reorders.

## Implementation Plan

### Phase 1: `generate server`

Add the `jp provider mcp` group and `generate server`, with the handshake check
and `--config-format`.
Add `jp_mcp::Client::list_tools`.
Independent; mergeable alone.

### Phase 2: `generate tools`

Add `generate tools` with every option except `--group`, the TOML description
comments, and the tool-name warning.
Depends on phase 1 for the connection flags.

### Phase 3: `--group`

Add `--group` once [RFD 055] is implemented.

### Phase 4: Documentation

Document both commands and the regeneration setup in `docs/features/mcp.md`.
Can ship with phase 2.

## References

- [RFD 048]: Four-Channel Output Model (stdout for data, stderr for progress)
- [RFD 055]: Tool Groups
- [MCP tool annotations]
- `crates/jp_config/src/providers/mcp.rs`: `McpProviderConfig`
- `crates/jp_cli/src/cmd/provider.rs`: the `jp provider` command

[MCP tool annotations]: https://modelcontextprotocol.io/specification/2025-06-18/server/tools#tool
[RFD 048]: ../048-four-channel-output-model.md
[RFD 055]: ../055-tool-groups.md
