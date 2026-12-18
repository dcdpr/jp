# RFD D62: Configurable Tool Parameter Visibility

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-08-18
- **Extends**: [RFD 042]
- **Summary**: Adds an `enabled` flag on tool parameters to hide disabled
  parameters from model schemas and reject model-supplied values.

## Summary

This RFD adds an `enabled` flag to tool parameter configuration.
A parameter with `enabled = false` is omitted from the JSON Schema sent to the
model and from `describe_tools`, and is rejected if the model supplies it, while
the host still injects any configured `default` value.
Configuration layers can toggle `enabled` to keep context-specific parameters
hidden by default and expose them only when needed.

## Motivation

Some tool parameters are useful to the model only in specific contexts.
However, parameter visibility in JP is binary and permanent: a parameter is
either included in the schema for every conversation or omitted entirely.

Consider a tool that usually operates on the workspace root, but occasionally
needs to target another directory, such as a second build workspace inside the
repository or a checkout mounted alongside it.
Two designs are available without per-layer visibility:

1. **Declare the parameter unconditionally.** Every conversation includes an
   argument the model must reason about and can misuse, even though most
   conversations do not need it.
2. **Move the setting into `options`.** Options are configured by the host,
   hidden from the model, and fixed for the entire conversation.
   Because the host sets the value, the model cannot target one directory and
   then another within the same conversation.

Moving the setting to `options` works when the user should always fix the value.
However, JP conflates *who chooses the value* with *when the model is allowed to
choose it*.
Because visibility is tied to the parameter's declaration, a parameter cannot be
hidden by default and exposed on demand: declaring it as a parameter exposes it
everywhere, while moving it to `options` puts it permanently out of the model's
reach.

## Design

### Configuration

`ToolParameterConfig` gains an `enabled` boolean field:

```toml
[conversation.tools.run_build.parameters.root]
type = "string"
enabled = false
summary = "Directory to build in. Defaults to the workspace root."
```

A later config layer can re-enable the parameter:

```toml
[conversation.tools.run_build.parameters.root]
enabled = true
default = "crates/some-project"
```

`enabled` defaults to `true`, leaving existing configurations unchanged.

### Scope: top-level parameters only

`ToolParameterConfig` doubles as a recursive JSON Schema node (`properties`
describes an object's fields, and `items` describes an array's elements), so
adding a field to `ToolParameterConfig` exposes that field at every level of the
schema tree.

`enabled` is honored only on entries directly under `parameters`.
Setting `enabled` on a nested `properties` entry or inside `items` is a **config
error** that reports the full path to the offending entry.

Rejecting nested `enabled` settings rather than ignoring them prevents silent
misconfiguration.
Because `ToolParameterConfig` is recursive, schema completion offers `enabled`
on nested nodes and the parser accepts it.
Ignoring the field there would let the config load cleanly while leaving the
nested field visible to the model.

Restricting `enabled` to top-level parameters covers the motivating use case and
avoids the edge cases of recursive visibility: whether disabling an object
property also removes it from the parent object's `required` list, whether a
nested `default` is injected when the parent object itself is omitted, and what
disabling `items` means for an array.

This load-time validation rule is a stopgap for the shared recursive type.
Splitting `ToolParameterConfig` into a top-level parameter type (with `enabled`)
and a nested schema-node type (without it) would make nested `enabled` fields
unrepresentable in the schema and eliminate the validation check, but that
refactoring is not required to ship this feature.

### Behavior of disabled parameters

A disabled parameter is completely hidden from the model:

- It is omitted from the JSON Schema sent to the provider.
- It is omitted from `describe_tools` output.
- It is rejected if the model supplies it anyway.

All three rules follow from removing the parameter from the tool's resolved
definition, for every tool source.
The provider is sent the definitions the in-process tool server ([RFD 109])
holds (`TerminalExecutorSource::advertised`), `describe_tools` reads its docs
from the same definitions, and every tool call, whatever its source, passes
through that server's argument validation (`validate_arguments` in
`crates/jp_mcp/src/server/service.rs`) before the Host is asked to admit it.
That validation calls `validate_tool_arguments`
(`crates/jp_tool/src/definition.rs`), which rejects any argument the definition
does not declare.
A model that guesses a disabled parameter's name (from earlier conversation
history or ordinary schema noncompliance) is therefore refused for local, MCP,
builtin, and plugin tools alike, with no check of its own.

This matters because `parameters` already applies to MCP tools (unlike
`options`, which [RFD 042] scoped to local tools), so `enabled` must work across
all tool sources.

**This RFD therefore adds one step to the tool server's argument handling:**
after validating the model's arguments, it injects the configured `default` of
each disabled parameter.

### Scope of argument preprocessing

The tool server already handles arguments the same way for every tool source: it
coerces them to the schema, fills the `default` of an omitted *required*
parameter (`apply_parameter_defaults`), and rejects missing required arguments
and undeclared ones.
This RFD leaves that unchanged.
An enabled optional parameter the model omits reaches the tool omitted, so the
tool applies its own default: JSON Schema treats `default` as an annotation
rather than a value for the caller to populate, and a tool may distinguish an
omitted field from an explicitly supplied one even when the values match.

A disabled parameter is the exception: the model cannot see it, so its
configured `default` is the only way a value reaches the tool, and the tool
server injects it whether or not the parameter is `required`.
Configurations without disabled parameters therefore behave identically to
existing releases.

### Disabled and `required` are orthogonal

`required` specifies whether a parameter must have a value, while `enabled`
specifies whether the model sees and can supply that parameter.
Combining `enabled = false` with `required = true` means the parameter is
mandatory for the tool, but the host supplies its value rather than the model:

|                    | `enabled = true`     | `enabled = false`                                          |
| ------------------ | -------------------- | ---------------------------------------------------------- |
| `required = false` | Model may supply it  | Tool falls back to its own default                         |
| `required = true`  | Model must supply it | `default` is mandatory; the config is rejected without one |

Two validation rules enforce this behavior:

**Argument validation checks only enabled parameters.** Because the model cannot
see a disabled parameter, tool call validation does not require the model to
supply it.
Validating against all configured parameters would fail every call when a
disabled parameter is marked `required = true`.

**Config resolution rejects `enabled = false` + `required = true` without a
`default`.** Without a `default`, the model cannot supply the parameter, the
host injects nothing, argument validation skips it, and the tool (which has no
visibility metadata) cannot distinguish it from an omitted optional parameter.
A mandatory value would never reach the tool.
Because this is a static configuration error rather than a runtime condition, JP
rejects it at config load time, following the precedent of
`reject_access_on_non_local_tools`.

An MCP server can require a parameter without JP's configuration saying so, and
its schema is only known once JP lists the server's tools, after config load.
The same rule therefore also runs when the tool's definition is resolved (see
[MCP tools](#mcp-tools)), where a parameter the server requires counts as
`required = true`.

### Default injection

For an enabled parameter, the host injects a `default` only when the parameter
is `required`: `apply_parameter_defaults` fills it before validation runs,
because models routinely omit defaulted parameters even when marked `required`.
An enabled optional parameter the model omits reaches the tool omitted.

Because a valid tool call always omits disabled parameters, the tool server
gives a disabled parameter with a `default` that value on every call, `required`
or not:

```toml
[conversation.tools.run_build.parameters.root]
enabled = false
default = "crates/some-project"
```

The tool receives `root = "crates/some-project"` just as if the model had passed
it.
Pinning a parameter to a fixed value therefore requires no separate mechanism
beyond setting `enabled = false` and `default`.

`apply_parameter_defaults` cannot provide this: it fills only required
parameters, and it works from the definition, which no longer declares a
disabled parameter.
The tool server instead injects the default of every disabled parameter from the
tool's configuration, after validating the model's arguments, and leaves enabled
parameters to `apply_parameter_defaults`.
The injection follows validation because the injected argument is one the
definition does not declare.

**Default injection for enabled parameters remains unchanged across all tool
sources.** Restricting default injection to disabled parameters would break
existing tool configurations: when a model omits an enabled, required parameter
that has a `default`, the call succeeds rather than recording a failed tool call
in the conversation stream and forcing a retry.

### MCP tools

An MCP tool's definition is the server's `inputSchema` with JP's `parameters`
entries applied over it (`with_overrides` in
`crates/jp_mcp/src/server/json_schema.rs`), so the server and the configuration
need not name the same parameters.
Each combination resolves as follows:

- **A disabled entry names a parameter the server declares.** `with_overrides`
  removes it from the definition's `properties` and from its `required` list.
  Its `default` is validated against the server's declaration before the
  removal, as an enabled parameter's is.
- **The server requires that parameter and the entry has no `default`.**
  Resolving the definition fails with a schema error naming the parameter, so
  the tool is dropped from the request with a warning, as any tool whose schema
  fails validation is, and a query that names it with `--tool-use` fails.
  Without the error, every call would reach the server missing an argument it
  requires.
- **A disabled entry names a parameter the server does not declare.** The entry
  adds nothing to the definition, so it needs no `type`.
  Its `default`, if any, is still injected, just as the configuration already
  lets an MCP tool carry an enabled parameter its server does not declare.
- **The server declares a parameter the configuration does not name.** It stays
  enabled, as it is without this RFD.

### Stored vs. effective argument maps

The stored `ToolCallRequest` keeps the model's raw arguments: the turn
coordinator commits it as the provider streams it
(`crates/jp_cli/src/cmd/query/turn/coordinator.rs`), and neither the tool
server's argument handling nor a `run = "edit"` change writes back to it.
Because stored requests are replayed to providers as conversation history,
persisting an injected default would expose a disabled parameter to the model on
subsequent turns.

Injection therefore produces a separate **effective** argument map used by every
stage that inspects or executes the call:

| Map       | Contents                                 | Used for                                                               |
| --------- | ---------------------------------------- | ---------------------------------------------------------------------- |
| Stored    | Exactly what the model emitted           | The conversation stream; replay to providers as history                |
| Effective | Stored, plus disabled-parameter defaults | Permission prompts, argument formatting, rendering, tracing, execution |

**Injection runs before the tool server asks the Host to admit the call.** The
Host builds its approval prompt (`permission_info`) and the call header from the
arguments that request carries (`Interaction::Prepare`), not from the stored
`ToolCallRequest`, so the prompt shows the injected default.
A prompt built from the model's arguments would never show it, because the model
never emits a disabled parameter.

For example, a tool configured with `run = "ask"` and a disabled `root`
parameter defaulting to a second build directory would otherwise prompt the user
to approve a call with no `root` argument (implying the workspace root) and then
execute in the second directory.

The call header hides arguments equal to their parameter's `default`
(`omit_default_arguments` in `crates/jp_cli/src/render/tool.rs`), which would
hide every injected one, so it keeps the arguments of disabled parameters: the
model did not choose them, and the user should see what was chosen for it.

If the user modifies arguments via `run = "edit"`, the tool server validates the
edited map again before running the call, so the final prompt and the executed
call remain consistent.
The edited map starts from the effective one and so already holds the injected
default; how that second validation treats disabled parameters is an open
question (see Risks and Open Questions).
As with existing default injection, the arguments passed to the tool differ from
the raw `ToolCallRequest` stored in the conversation stream, which affects
stream auditing and replay, but the user approving the call always sees the
effective arguments.

### Tools stay ignorant of visibility

Tools do not receive metadata about which parameters are disabled; a tool simply
reads its arguments and applies its own fallback when an optional argument is
omitted.

Exposing the set of disabled parameters to tools would push visibility logic
into every tool that needs a context-dependent default, even though the
disabled-parameter `default` injection handles that case.
If a future tool cannot express its behavior through a default value, visibility
metadata can be exposed then.

### Relationship to tool options

Options and parameters serve distinct roles:

- An **option** is a host-configured setting that the model should never choose,
  such as a credential, a feature toggle, or an environment setting.
  Options never appear in the tool schema.
- A **parameter** is an input that the model can choose when appropriate.
  Without `enabled`, hiding a parameter in most contexts required converting it
  into an option, which also prevented the model from choosing it in contexts
  where it should be exposed.

The rule for choosing between them is simple: if the model should ever choose
the value, declare it as a parameter and use `enabled` to control which contexts
expose it.

## Drawbacks

**Effective parameter visibility depends on merged config layers, with no CLI
command to inspect it.** Reading a single tool configuration file does not show
what the model sees across merged layers.
`jp config show` prints only a commented template of available keys (or default
values with `--defaults`) rather than the merged configuration, and it does not
load conversation state.
A user investigating why the model ignores a documented parameter has no command
to check whether a layer disabled it.
[RFD 060] proposes
`--explain=conversation.tools.<tool>.parameters.<name>.enabled`, which would
provide this diagnostic, but [RFD 060] is still in Discussion.

**Three interacting parameter settings.** Combining `enabled`, `required`, and
`default` creates eight configuration states, one of which (`enabled = false`
with `required = true` and no `default`) is rejected at config resolution.
Authors must track a third setting when reading tool parameter definitions, and
the invalid combination is only surfaced when config loading fails.

## Alternatives

**Use `options` instead.** Keeping context-specific settings in `options`
requires no changes and works when the value is fixed for the entire
conversation, but it cannot expose the parameter to the model in contexts where
the model should choose the value.

**Keep [RFD 042]'s rejection of hidden parameters.** [RFD 042] considered and
rejected "hidden parameters that the LLM doesn't see but the tool reads" on two
grounds, both of which JP's current design addresses:

- *"The LLM might hallucinate values for these hidden parameters."* The tool
  server's validation rejects any call that supplies a disabled parameter, for
  every tool source, because the definition it validates against does not
  declare one.
- *"Validation might reject tool calls that omit them."* Validation checks only
  the enabled parameters the definition declares, and the tool server injects a
  disabled parameter's default after validation.

This RFD preserves [RFD 042]'s core distinction: a setting the model should
never choose belongs in `options`, whereas a parameter that is relevant to the
model only in specific contexts stays in `parameters` and uses `enabled` to
control its visibility.

**Tool groups ([RFD 055], [RFD 056], [RFD 057]).** Swapping entire tool
definitions per context so that specific contexts supply a variant with the
extra parameter would duplicate the tool definition just to toggle a single
field, and tool groups are still in Discussion.

**Name the flag `hidden` instead of `enabled`.** `hidden` implies a display-only
setting, whereas a disabled parameter is also rejected at call time.

**Split visibility into `state` and `allow_toggle` ([RFD 081]).** Tools separate
whether a tool is enabled from whether later config layers may toggle it.
No current use case requires locking a parameter's visibility against later
layers, so a single `enabled` boolean is simpler and can be split later if
needed.

## Non-Goals

- **Conditional visibility.** Visibility is configured statically per layer;
  parameters cannot be enabled dynamically based on expressions or other
  parameter values.
- **Per-call visibility.** Parameter visibility is fixed when tool definitions
  are resolved for an invocation.
- **Recursive visibility.** Setting `enabled` on nested `properties` or `items`
  is a configuration error.
- **Changing `options`.** Tool options keep their existing semantics.
- **Changing default injection for enabled parameters.** An enabled parameter
  keeps the existing behavior across all tool sources: an omitted required
  parameter receives its `default`, and an omitted optional one stays absent.
- **Exposing disabled-parameter metadata to tools.** Tools receive only the
  effective argument map.

## Risks and Open Questions

**Disabled parameters in a `run = "edit"` call.** `run = "edit"` lets the user
modify tool call arguments before approval, starting from the effective map, so
an edited call always holds every disabled parameter that has a `default`.
The tool server validates the edited map again (`run_call` in
`crates/jp_mcp/src/server/service.rs`), and that validation rejects any argument
the definition does not declare, so as written it would refuse every edited call
to a tool with a disabled parameter.
The model's own arguments were already validated before the edit, so a disabled
parameter in the edited map came from the injection or from the user, and
`enabled = false` restricts the model rather than the user.
The second validation should therefore accept disabled parameters, which makes a
user-supplied value for one a valid host override.
The alternative, stripping disabled parameters before the second validation and
injecting them again, would silently discard a user's override.

**Interaction with [RFD D10].** [RFD D10] moves parameter defaults and argument
validation into `StdioRuntime` (one of several per-source runtimes), whereas
this RFD relies on the tool server validating every call above per-source
dispatch, and injects disabled-parameter defaults there.
Because [RFD D10] is still a Draft, it does not block this RFD, but its
migration plan will need updating to keep the visibility check above the
per-source runtimes.

## Implementation Plan

**Phase 1: Config field and schema filtering.** Add `enabled` (defaulting to
`true`) to `ToolParameterConfig`.
Filter disabled parameters out of the resolved tool definitions
(`tool_definitions` in `crates/jp_mcp/src/server.rs`), which feed the provider
schema, `describe_tools`, and the tool server's argument validation, so a
model-supplied disabled parameter is refused as undeclared for every tool
source.
Reject `enabled` on nested schema nodes (`properties` and `items`), and reject
`enabled = false` with `required = true` and no `default` during config
resolution, and again in `with_overrides` for a parameter an MCP server
requires.
This phase can merge independently and leaves existing behavior unchanged when
no parameters are disabled.
Until Phase 2 lands, a disabled parameter reaches the tool omitted.

**Phase 2: Default injection and the effective argument map.** In the tool
server's `validate_arguments`, after validating the model's arguments, inject
the configured `default` of each disabled parameter to produce the effective
argument map, and let the validation that follows a `run = "edit"` accept
disabled parameters.
Make `omit_default_arguments` (`crates/jp_cli/src/render/tool.rs`) keep
disabled parameters, so the call header shows their injected defaults; the
approval prompt needs no change, since the Host builds it from the arguments
the tool server prepared.
Depends on Phase 1.

`apply_parameter_defaults`, which handles enabled parameters, requires no
changes, and when no parameters are disabled, schemas, arguments, and wire
payloads across all tool sources remain unchanged.

## References

- `crates/jp_config/src/conversation/tool.rs`: Defines `ToolParameterConfig`,
  including its recursive `properties` and `items` fields.
- `crates/jp_tool/src/definition.rs`: Defines `apply_parameter_defaults` and
  `validate_tool_arguments`.
- `crates/jp_mcp/src/server.rs`: Defines `tool_definitions` and the
  `execute_local`, `execute_mcp`, and `execute_builtin` dispatch paths.
- `crates/jp_mcp/src/server/service.rs`: Defines `validate_arguments` and
  `run_call`, which validate every call before the Host admits it and again
  after a Host edit.
- `crates/jp_cli/src/cmd/query/tool/mcp_executor/call.rs`: Defines the Host's
  `arguments` and `permission_info`, read from the arguments the tool server
  prepared.
- `crates/jp_cli/src/cmd/query/turn_start.rs`: Sends the provider the
  definitions the tool server advertises.
- `crates/jp_cli/src/render/tool.rs`: Defines `omit_default_arguments`, which
  must keep disabled parameters.
- `crates/jp_cli/src/cmd/config/show.rs`: Implements `jp config show`.
- [RFD 109]: The in-process tool server every tool call passes through.
- [RFD D10]: Unified tool execution model, which moves parameter defaults and
  validation into per-source runtimes below the tool server.
- [RFD 042]: Tool options and the rejected "hidden parameters" alternative that
  this RFD revisits.
- [RFD 055], [RFD 056], [RFD 057]: Tool groups.
- [RFD 060]: Config explain (`--explain`), which would report effective
  parameter visibility across layers.
- [RFD 081]: The tool-level `state` and `allow_toggle` split.
- [Issue 208]: Tool templates with parameter constraints (`fixed`, `default`,
  `enum`, `remove`) and host-side call validation.
  This RFD implements the first slice of that design with a single boolean on
  the existing `parameters` map, without templating or multiple exposures:
  `enabled = false` corresponds to `remove`, and `enabled = false` with a
  `default` corresponds to `fixed`.
- [PR 998]: Resolved tool schema validation, which built the `with_overrides`
  path this RFD extends.

[Issue 208]: https://github.com/dcdpr/jp/issues/208
[PR 998]: https://github.com/dcdpr/jp/pull/998
[RFD 042]: ../042-tool-options.md
[RFD 055]: ../055-tool-groups.md
[RFD 056]: ../056-group-configuration-defaults.md
[RFD 057]: ../057-group-configuration-overrides.md
[RFD 060]: ../060-config-explain.md
[RFD 081]: ../081-decompose-tool-enable-into-state-and-allow_toggle.md
[RFD 109]: ../109-in-process-jp-mcp-server.md
[RFD D10]: D10-unified-tool-execution-model.md
