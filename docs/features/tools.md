# Workspace Tools

Tools let the assistant call programs and services while working on a
conversation.
Each tool is configured under `conversation.tools.<name>`, where `<name>` is the
name sent to the model.

Tool configuration follows the normal [configuration loading and ordering
rules].
A later layer can override one field without repeating the rest of the tool
definition.

## Tool Sources

Every tool has a `source`:

| Source                           | Definition                                                                         |
| -------------------------------- | ---------------------------------------------------------------------------------- |
| `builtin`                        | Implemented inside JP.                                                             |
| `local`                          | Runs a configured command. JP configuration defines its parameters.                |
| `mcp.<server>`                   | Uses the same-named tool from an MCP server. The server defines its parameters.    |
| `mcp.<server>.<tool>`            | Uses a differently named tool from an MCP server. This allows a local alias.       |
| `plugin.command.<plugin>`        | Asks a command plugin to answer the call. JP configuration defines its parameters. |
| `plugin.command.<plugin>.<tool>` | Asks a command plugin for a differently named tool.                                |

For example, a local tool starts with a complete definition:

```toml
[conversation.tools.word_count]
source = "local"
command = "word-count {{tool.arguments.path}}"
summary = "Count the words in a file."

[conversation.tools.word_count.parameters.path]
type = "string"
required = true
summary = "File to count."
```

An MCP tool points at a configured server:

```toml
[conversation.tools.create_note]
source = "mcp.notes.create_note"
```

JP fetches the MCP tool definition from the server when resolving the tools for
a query.

A command plugin tool runs through the plugin, which receives
`plugins.command.<plugin>.options` as the query resolved them:

```toml
[conversation.tools.ticket_create]
source = "plugin.command.ticket.create"

[conversation.tools.ticket_create.style]
# Ask the plugin to describe the call before it runs.
parameters = "tool"
```

`style.parameters = "tool"` asks the tool itself to format its arguments: a
local tool's command, or the plugin, runs with the action `format_arguments`
instead of `run`.
Only local and command plugin tools support it.

## Parameter Schemas

A parameter schema describes one argument the model may send in a tool call.
Local tool definitions need complete parameter schemas.
JP supplies schemas for built-in tools.
MCP tools inherit their schemas from the server and use configuration only for
overrides.

Supported JSON types are:

- `array`
- `boolean`
- `integer`
- `null`
- `number`
- `object`
- `string`

The available settings are:

| Setting       | Meaning                                                                                                            |
| ------------- | ------------------------------------------------------------------------------------------------------------------ |
| `type`        | Accepted JSON type, or an array of accepted types.                                                                 |
| `required`    | Whether the argument must be present.                                                                              |
| `default`     | The value the tool uses when the argument is omitted. See [Defaults](#defaults).                                   |
| `enum`        | Complete values accepted by this schema node.                                                                      |
| `summary`     | Short description included in the schema sent to the model.                                                        |
| `description` | Detailed documentation available through `describe_tools`. Used as the schema description when `summary` is unset. |
| `examples`    | Usage examples available through `describe_tools`.                                                                 |
| `items`       | Schema applied to every element of an array.                                                                       |
| `properties`  | Schemas for fields of an object.                                                                                   |

### Defaults

A `default` states what the tool does when the model leaves the argument out.
It is advertised to the model, and the `json` and `function_call` parameter
styles leave an argument equal to it out of the call header, since leaving it
out of the call would change nothing.

JP passes an omitted argument to the tool as omitted, so the tool applies the
default itself.
The exception is a `required` parameter with a `default`: JP fills in the
default when the model leaves it out, rather than failing the call.

Set `default` only to the value the tool treats exactly like an omitted
argument.
If the tool does not apply that value itself when the argument is omitted, mark
the parameter `required = true`, so JP fills the default in, or change the tool
to apply it.

Only a `default` set in JP's configuration hides an argument.
A default an MCP server declares in its own schema is passed on to the model but
not used for the call header, since JP cannot tell whether the server applies
it.

### Arrays

An array must define `items`:

```toml
[conversation.tools.my_tool.parameters.tags]
type = "array"
required = true
summary = "Tags to attach."

[conversation.tools.my_tool.parameters.tags.items]
type = "string"
```

The dotted form is equivalent and is convenient for short schemas:

```toml
[conversation.tools.my_tool.parameters.tags]
type = "array"
items.type = "string"
```

### Objects

Object fields live under `properties` and may contain their own arrays or
objects:

```toml
[conversation.tools.my_tool.parameters.target]
type = "object"
required = true

[conversation.tools.my_tool.parameters.target.properties.path]
type = "string"
required = true

[conversation.tools.my_tool.parameters.target.properties.labels]
type = "array"
items.type = "string"
```

## MCP Parameter Overrides

MCP configuration is an overlay on the server schema.
The server's schema is the source of truth: JP keeps it as written and applies
only the fields configuration sets, so anything left unset is inherited.

For example, suppose an MCP server defines `tags` as an array of strings.
JP can restrict the allowed tags without repeating either type:

```toml
[conversation.tools.bear_note_create]
source = "mcp.grizzly"

[conversation.tools.bear_note_create.parameters.tags.items]
enum = ["projects/jp", "task", "idea"]
```

The effective schema is:

```json
{
  "type": "array",
  "items": {
    "type": "string",
    "enum": ["projects/jp", "task", "idea"]
  }
}
```

Repeating inherited types is accepted when they match the server:

```toml
[conversation.tools.bear_note_create.parameters.tags]
type = "array"

[conversation.tools.bear_note_create.parameters.tags.items]
type = "string"
enum = ["projects/jp", "task", "idea"]
```

The override rules are:

- `type` may be omitted.
  If set, it must declare the same type set as the MCP schema.
  Order does not matter, and a single-element array is equivalent to the bare
  string, so `["null", "string"]`, `["string", "null"]`, and `"string"` are
  interchangeable.
- `required = true` may make an optional server parameter required.
- `required = false` cannot make a server-required parameter optional.
- An unset `enum` inherits the server enum.
- `enum = []` removes an inherited enum.
- `items` and `properties` merge recursively, so a nested override does not
  replace the rest of the inherited shape.

### Referenced Types

Servers usually send named types by reference.
An enum parameter arrives as `{"$ref": "#/$defs/EntryType"}`, with the
definition in a `$defs` block at the root of the tool's schema, and an optional
nested struct arrives as `anyOf` with a `$ref` branch and a `null` branch.

The schema reaches the model provider as the server wrote it, references
included.
JP reads through same-document pointers when it validates and when it checks
arguments, so a referenced enum constrains values exactly as an inline one
would, and nothing has to be restated in configuration.

An override may narrow a referenced parameter without expanding it.
Setting `items.enum` on an array whose item type is a reference adds the enum
next to the reference and leaves the definition alone.

A reference JP cannot resolve, meaning anything that does not point into the
tool's own document, leaves that node without a usable type.
Describe the parameter in configuration when that happens.

### Provider Differences

Providers accept different subsets of JSON Schema, and each one adapts the
schema itself.
OpenAI, Google, Anthropic, Cerebras, OpenRouter, llama.cpp, and vLLM all accept
references and definitions.
Ollama does not, so its schemas are expanded before the request is sent.
It also ignores keywords outside a small set, keeping `type`, `description`,
`enum`, `items`, `anyOf`, `properties` and `required`, so constraints such as
`default` or `pattern` do not reach a model served through it.

Recursive types, where a definition refers to itself, are forwarded as written.
Anthropic and Cerebras reject them, and the error comes from the API rather than
from JP, so no configuration change is needed if they add support later.
Expanding one for Ollama is not possible either, so its innermost reference is
left in place.

## Enum Scope

`enum` always constrains the value at the location where it appears.

For a scalar parameter, put it on the parameter:

```toml
[conversation.tools.my_tool.parameters.action]
type = "string"
enum = ["create", "update", "delete"]
```

For array elements, put it under `items`:

```toml
[conversation.tools.my_tool.parameters.tags]
type = "array"
items.type = "string"
items.enum = ["task", "idea"]
```

An enum directly on an array constrains complete arrays.
Every enum value must therefore be an array:

```toml
[conversation.tools.my_tool.parameters.tags]
type = "array"
items.type = "string"
enum = [
    ["task"],
    ["task", "idea"],
]
```

This accepts exactly `["task"]` and `["task", "idea"]`.
It does not mean that `"task"` and `"idea"` are independently valid elements.

A single enum value can force one exact value:

```toml
[conversation.tools.my_tool.parameters.format]
type = "string"
enum = ["json"]
```

## Parameters And Options

Parameters are controlled by the model and appear in tool call arguments.
Options are static user configuration passed to the tool at runtime.

Each tool defines which options it accepts.
For example, a tool that documents a `mode` option could be configured as:

```toml
[conversation.tools.my_tool.options]
mode = "strict"
```

Use `parameters` for the model-facing interface.
Use `options` for behavior that the user selects and the model must not change.

## Response Size

JP caps each tool response recorded in the conversation and sent to the
assistant at `size_threshold` (default: `256KB`).
The limit applies to the response text.
Images and other non-text content in an MCP result are not measured; when the
text is truncated, they are dropped along with it.

Responses exceeding this limit are truncated with a marker showing the original
and truncated sizes:

```text
... [truncated, 623.0 KB → 256.0 KB]
```

Terminal output is unaffected: the tool's `style` settings control how much of
the original response is shown or linked.
For visible tools, JP prints a notice to stderr showing how much was sent; a
tool with `style.hidden = true` is truncated without printing a notice:

```text
fs_list_files: sent 256.0 KB of 3.1 MB to the assistant (size_threshold)
```

Raise `size_threshold` for tools that return large payloads, or lower the
default for all tools:

```toml
[conversation.tools.'*']
size_threshold = "128KB"

[conversation.tools.cargo_expand]
size_threshold = "1MB"
```

Accepted values are a binary size (`"512KB"`, `"1MB"`), a byte count, or
`"unlimited"`.
JP rejects values below `"1KB"`; set `result = "skip"` to omit a tool's
response.

When the provider route serving a request enforces a lower limit than
`size_threshold`, the provider limit applies instead, even when `size_threshold
= "unlimited"`.
The limit follows the route: if JP switches credentials mid-turn, for example
from a subscription to an API key, responses after the switch are held to the
new route's limit.
On the Anthropic subscription ACP flow, Claude Code keeps at most 500,000
characters inline per tool result, so JP enforces a 500,000-byte ceiling.
If a turn starts on an API key and switches to the subscription mid-turn, Claude
Code applies its default limit of 50,000 characters for the rest of that turn,
and a larger result ends the turn with a file-reference error.
The stderr notice identifies which limit applied: `size_threshold` or `provider
limit`.

The limit applies per response.
Multiple tool responses in a single turn can each stay within the limit while
adding up to a larger total.

## Schema Validation

JP validates the effective schema after local configuration or MCP overrides
have been resolved and before sending a request to a model provider.
Validation rejects:

- Unsupported or duplicate type names.
- Local and built-in parameters without a type.
- Arrays without an item schema.
- `items` on a non-array type.
- `properties` on a non-object type.
- Duplicate or type-incompatible enum values.
- Defaults that the parameter, item, or property schema rejects, including a
  default outside an `enum`.
- MCP type overrides that disagree with the server.

Errors include the tool and parameter path:

```text
Invalid schema at `conversation.tools.bear_note_create.parameters.tags.enum`:
enum value "projects/jp" has type string, but the schema requires array; use
`conversation.tools.bear_note_create.parameters.tags.items.enum` to constrain
array elements
```

The path is a full configuration key, so it can be pasted into a TOML table
header or a `--cfg` assignment.

This validation happens before the provider request, so a bad schema does not
become an HTTP error from the model provider.

A tool whose schema fails validation is dropped from the request and the rest of
the query proceeds, the same way a tool backed by an unavailable MCP server is
dropped.
The reason is logged at warning level, which the terminal does not show by
default, so run with `-v` when a tool you expect is missing.

Naming that tool with `--tool-use` is the exception.
Asking for a tool explicitly and receiving a request without it is worse than an
error, so JP fails the query instead.

## Compatibility Notes

Existing scalar parameters and complete local schemas keep the same syntax.
Existing MCP overrides that repeat matching types also remain valid.

Configurations need attention when they rely on one of these forms:

- A scalar enum placed directly on an array.
  Move it to `items.enum`.
- An MCP override that changes a server-declared type.
  Match the server type or remove the redundant override.
- An array without `items`, or a local parameter without `type`.
  Complete the schema so JP can validate it locally.
- An array enum containing complete arrays that depended on provider-specific
  flattening.
  Complete-array enums retain their JSON Schema meaning; use `items.enum` to
  constrain individual elements.
- `enum = []` on an MCP parameter.
  This explicitly removes the inherited enum; omit the setting to inherit it.
- An override that exists only to restate a referenced type, such as an
  `items.type` added because JP could not read `$defs`.
  Referenced types now resolve on their own, and dropping the override lets the
  server's allowed values through as a real `enum`.
- A narrowed `enum` on a parameter whose inherited `default` falls outside the
  narrowed set.
  Override `default` as well, or widen the `enum` to include it.

[configuration loading and ordering rules]: ../configuration.md
