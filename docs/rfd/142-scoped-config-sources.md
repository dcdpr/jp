# RFD 142: Scoped Config Sources

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-27
- **Extends**: [RFD 038]
- **Requires**: [RFD 141]
- **Summary**: Lets a `--cfg` source name one config path and a combine
  strategy: `<source>[:<scope>[:<strategy>]]`.

## Summary

`--cfg` sources accept two optional suffixes: `<source>[:<scope>[:<strategy>]]`.
The `<scope>` narrows the loaded source to a single config path, and the
`<strategy>` controls how the narrowed values combine with the target config
(`merge`, `replace`, or `keep`).
When paired with a scope or strategy, `WORKSPACE` acts as a config source rather
than a full reset, letting an existing conversation adopt specific values from
the workspace config without discarding the rest of its state.

## Motivation

Under [RFD 141], an existing conversation resolves exclusively from its stored
config.
Values from config files enter an existing conversation only through explicit
`--cfg` directives, and the two existing directives are too coarse for partial
updates:

- `--cfg=WORKSPACE` adopts the entire workspace config and discards the
  conversation's accumulated state ([RFD 038]).
- `--cfg <file>` loads an entire file, which works only when the desired value
  lives in a dedicated file.

Common workflows fall between these two options:

- Importing a label rule declared inline in `.jp/config.toml`, which has no
  standalone file.
- Applying only the tool settings or only the assistant settings from a persona
  file that defines both.
- Adopting tools added to the workspace after the conversation started, without
  listing every new tool file individually.

Without a scoped directive, each of these requires `--cfg=WORKSPACE`, which
discards the persona, model, and tool choices the conversation has accumulated.

## Design

### Overview

```sh
# Take the workspace's label rules, as a new conversation would get them.
jp query -c WORKSPACE:conversation.labels

# Take one tool definition.
jp query -c WORKSPACE:conversation.tools.my_tool

# Apply only the tool settings of the `dev` persona.
jp query -c dev:conversation.tools

# Make the conversation's label rules exactly those of a file.
jp query -c ./labels.toml:conversation.labels:replace

# Add everything the workspace has that the conversation lacks.
jp query -c WORKSPACE::keep
```

| Part         | Meaning                                                        | When omitted                                  |
| ------------ | -------------------------------------------------------------- | --------------------------------------------- |
| `<source>`   | A config file path, a `config_load_paths` name, or `WORKSPACE` | Required                                      |
| `<scope>`    | A config key path                                              | The whole source                              |
| `<strategy>` | `merge`, `replace`, or `keep`                                  | `merge` for a file, `replace` for `WORKSPACE` |

A scoped directive is processed in position within the left-to-right `--cfg`
list ([RFD 008]).

### Grammar

Suffixes apply to `--cfg` arguments that parse as a path or keyword (no leading
`@`, no leading `{`, and no `=`).
`key=value` and JSON directives already target specific paths.

The parser splits suffixes from the right:

1. Extract up to two trailing `:`-separated segments.
   Any segment containing `/` or `\` terminates suffix extraction and remains
   part of `<source>`.
2. Two extracted segments parse as `<scope>:<strategy>`; a single segment parses
   as `<scope>`.
3. An empty `<scope>` (as in `<source>::<strategy>`) selects the whole source.

| Value                            | Source             | Scope                | Strategy  |
| -------------------------------- | ------------------ | -------------------- | --------- |
| `dev:assistant`                  | `dev`              | `assistant`          | default   |
| `dev:conversation.tools:replace` | `dev`              | `conversation.tools` | `replace` |
| `WORKSPACE::keep`                | `WORKSPACE`        | whole source         | `keep`    |
| `C:\cfg\dev.toml`                | `C:\cfg\dev.toml`  | whole source         | default   |
| `C:\cfg\dev.toml:assistant`      | `C:\cfg\dev.toml`  | `assistant`          | default   |
| `@notes:draft.toml`              | `notes:draft.toml` | whole source         | default   |

A leading `@` forces literal path interpretation without suffix parsing, just as
it does today.
Use `@` to load a file whose name contains a colon or a Windows drive-relative
path such as `C:notes.toml`.

The parser rejects invalid forms before reading any files:

- A `<scope>` that is not a valid config key fails with `"unknown config key"`,
  so typos do not surface as missing-file errors.
  If `<scope>` matches a strategy name (such as `dev:keep`), the error suggests
  `dev::keep`.
- A `<strategy>` other than `merge`, `replace`, or `keep`.
- An empty `<scope>` combined with `replace` (see [Strategies](#strategies)).
- `NONE` with any suffix.
- Trailing colons with an empty final segment, such as `dev:` or `dev::`.

### Scope

A `<scope>` is a dotted config key path using the same syntax as `--cfg
KEY=VALUE` and `PartialAppConfig::unset`.
It can address a section (`assistant`), a field (`assistant.model.id`), a map
(`conversation.tools`), or a single map entry (`providers.mcp.bookworm`), but
cannot address individual list elements.
The parser validates the path against the config schema up to the first map; map
entry keys below that point depend on the loaded source.

Applying a scope retains the source's values under that path and discards
everything outside it.
`jp_config` adds `PartialAppConfig::retain(path)` as the complement of
`unset(path)`: where `unset` clears the subtree at `path`, `retain` clears
everything outside `path`.

A scoped file source loads through the normal pipeline, resolving its `extends`
tree and searching across config roots ([RFD 035]), and narrows each resolved
file before applying it.
`dev:conversation.tools` therefore includes the tool settings from every file
that `dev.toml` extends.

### Strategies

A strategy determines how the narrowed source combines with the accumulated
config at `<scope>`.
The accumulated config is the state built by the directive list up to that point
(for an existing conversation, its stored config plus any preceding directives).

| Strategy  | Result at `<scope>`                                                                                            | Operation                  |
| --------- | -------------------------------------------------------------------------------------------------------------- | -------------------------- |
| `merge`   | Combines values field by field using each field's declared merge strategy, matching unscoped `--cfg <file>`.   | `PartialConfig::merge`     |
| `replace` | Replaces the target subtree with the source's values, clearing any fields absent from the source.              | `unset(scope)`, then merge |
| `keep`    | Preserves existing values in the accumulated config, filling only unset fields and inserting missing map keys. | `FillDefaults::fill_from`  |

Every strategy works with any source and any scope, except that `replace`
requires a non-empty `<scope>`.
Replacing the entire config is a full reset, which uses the unscoped reset
keywords and emits a `ConfigDelta::Reset` event ([RFD 038]).

#### Defaults

Adding a `<scope>` narrows a source without changing its default combination
strategy:

- File sources default to `merge`, matching unscoped `-c dev`.
- `WORKSPACE` defaults to `replace`, matching unscoped `-c WORKSPACE` (which
  aligns the config with the workspace).

`replace` is the wrong default for file sources because config files are partial
overlays rather than complete subtrees.
Running `dev:assistant` with `replace` would clear every `assistant` field not
set in `dev.toml` (such as `assistant.request.*`), and running
`dev:conversation.tools` with `replace` would strip the tool definitions in
`.jp/mcp/tools/` that `dev`'s enabled tools depend on.

Conversely, `merge` is the wrong default for `WORKSPACE` because a
conversation's stored config is an earlier snapshot of the same workspace files.
Merging the current workspace config over an older snapshot applies those files
twice; for example, an instruction edited in `.jp/config.toml` would appear in
the list in both its old and new forms.
Defaulting `WORKSPACE:<scope>` to `replace` gives it a single, predictable
meaning: the value a new conversation would receive at `<scope>`.

#### `keep`

`keep` performs the same gap-filling that `FillDefaults` uses for program
defaults:

- An optional scalar field is filled only when the accumulated config has no
  value for it and the conversation has not explicitly cleared it
  (`ConversationStream::config_unsets`).
- A map gains any keys absent from the accumulated config (tools, MCP servers,
  model aliases, command plugins, and label rules), while existing map entries
  remain untouched.
- Lists are never modified.

Because a conversation's stored config is a resolved `AppConfig` with program
defaults already materialized, most scalar fields are already set, so in
practice `keep` primarily inserts new map entries.
`-c WORKSPACE::keep` imports every tool, MCP server, model alias, plugin entry,
and label rule added to the workspace without altering anything the conversation
already configures.

Currently, `template.values` does not fill per key; its `FillDefaults`
implementation must be updated to insert missing keys so `keep` works uniformly
across all maps.

#### Choosing a strategy for `conversation.tools`

Because tool definitions and tool enablement share the `conversation.tools` map,
`WORKSPACE:conversation.tools` (which defaults to `replace`) resets both,
reverting any tools enabled by a persona back to their workspace defaults.
To import new tool definitions without disturbing existing tool settings, scope
to a specific tool (`WORKSPACE:conversation.tools.my_tool`) or use `keep`
(`WORKSPACE:conversation.tools:keep`).

### `WORKSPACE` as a source

Unscoped `WORKSPACE` remains the reset keyword defined in [RFD 038].
When given a `<scope>` or `<strategy>`, `WORKSPACE` acts as a config source
backed by the invocation's base partial ([RFD 079]), the same baseline that new
conversations start from and that unscoped `WORKSPACE` resets to:

- Before narrowing the base partial, JP resolves model aliases against the base
  partial's own alias map (`PartialAppConfig::resolve_model_aliases`).
  `WORKSPACE:assistant.model.id` therefore yields a resolved model ID without
  depending on the conversation's alias map.
- A scoped `WORKSPACE` is not a reset: it emits no `ResetDelta`, loads the
  conversation's stored config normally, and preserves the effect of earlier
  directives.
- Like unscoped `WORKSPACE`, it cannot be combined with `NONE`, which skips
  loading the base partial.

This establishes a clear invariant for testing: after applying
`WORKSPACE:<scope>`, the conversation's resolved config at `<scope>` equals that
of a newly created conversation in the same workspace with no directives.

### File sources and `loader.reset`

When a file source is loaded with a `<scope>` or `<strategy>`, JP ignores any
`loader.reset = "none"` declaration ([RFD 038]) in that file.
A scoped slice of a file is a partial overlay, not a standalone baseline; this
matches how `loader.reset` is ignored when a file is loaded transitively via
`extends`.

> [!TIP]
> [RFD 163] removes `loader.reset`, which leaves this rule with nothing to apply
> to.

### Recording

A scoped directive mutates the accumulated config in memory.
JP computes the turn's config delta in the usual way, by diffing the
conversation's stored config against the final resolved config.
A `replace` directive records as a standard `Apply` delta listing any cleared
paths in `unsets`.
No new event types or on-disk format changes are required.

### Where scoped sources are accepted

- `jp query --cfg`.
- The `cfg` list of a plugin's `query` message ([RFD 072]), which shares the
  same parser and uses the shared resolver from [RFD 141] to access the host's
  base partial.
- `jp config set --id <conversation>`, which applies directives to the
  conversation's config and records the resulting delta.
  When targeting a config file rather than a conversation, `jp config set`
  accepts scoped file sources with `merge` (since they produce a narrower
  partial) and rejects `WORKSPACE` and the `replace` and `keep` strategies, just
  as it rejects reset keywords.

### Claims and revert

[RFD 070] tracks which source last set each config leaf so `-C <source>` can
revert changes by source identity.
Once both RFDs are implemented (whichever lands second implements these rules),
scoped sources interact with claims as follows:

- **A scoped file source claims under the file's identity.** The claim identity
  is the source name (`dev`), while `<scope>` merely filters which fields the
  directive touches.
  [RFD 070] already decouples identity from content: editing a file preserves
  its identity, and fields from `extends` targets are claimed under the entry
  file.
  If each scope created a distinct identity, running `-c dev:assistant`, then
  `-c dev`, and then `-C dev` would leave `dev`'s assistant settings behind
  because the walk-back would stop at the separate `dev:assistant` claim.
- **`-C` accepts a `<scope>` filter without a `<strategy>`.** `-C
  dev:conversation.tools` reverts only the leaves claimed by `dev` under
  `conversation.tools`.
  Because revert scope is resolved from claim history, `-C` reads no config
  files.
- **`replace` claims the paths it clears.** In addition to claiming the fields
  it sets ([RFD 070]), a `replace` directive claims the fields it clears so a
  subsequent `-C dev` restores their previous values instead of leaving them
  cleared.
- **`keep` claims only the fields and map entries it actually fills.**
- **Scoped `WORKSPACE` directives claim under a single fixed identity** labelled
  `WORKSPACE`.

### Diagnostics

- When a source contains no values at `<scope>`, `merge` and `keep` make no
  changes and emit a warning on stderr.
- When a source contains no values at `<scope>`, `replace` clears `<scope>` as
  requested; if the accumulated config already has no values at `<scope>`, JP
  emits a warning on stderr.
- A directive that produces no net change records no config delta.

## Drawbacks

- **Colons gain syntactic meaning in `--cfg` values.** `-c notes:draft` loads a
  file named `notes:draft` today, whereas under this design it parses as a
  scoped source; prefixing with `@` (`-c @notes:draft`) restores literal path
  interpretation.
- **Two default strategies.** File sources default to `merge` while `WORKSPACE`
  defaults to `replace`, so users must learn both defaults (even though each
  matches its unscoped counterpart).
- **A broad scope on `WORKSPACE` overwrites existing settings without warning.**
  Running `-c WORKSPACE:assistant` on a conversation started with a persona
  replaces the persona's entire `assistant` section with the workspace's.
- **Importing a single subtree can leave dangling references.** Because a tool
  is configured under `conversation.tools` while its MCP server lives under
  `providers.mcp`, importing one without the other produces a tool whose server
  is not configured.
- **`merge` from `WORKSPACE` duplicates edited list entries.** Allowing
  `WORKSPACE:<scope>:merge` keeps strategies orthogonal to sources, even though
  merging workspace lists over an existing conversation's snapshot is rarely
  useful.

## Alternatives

### Bare config path as the directive

`-c conversation.labels` could be shorthand for importing that path from the
workspace config.
However, a `--cfg` value without `=` is currently resolved as a file path via
`config_load_paths` (`-c architect` loads a persona, and `-c review.v2` loads
`review.v2.toml`).
Sharing one namespace between config keys and file names would mean any newly
added config key could shadow a user's config file.

### `WORKSPACE.<path>`

[RFD 038] treats `WORKSPACE.toml` as a file path because it is not an exact
match for `WORKSPACE`.
Using `.` as the scope separator would make `WORKSPACE.conversation` ambiguous
with a file named `WORKSPACE.conversation`.

### Single default strategy for all sources

Defaulting every source to `replace` breaks partial file overlays, while
defaulting every source to `merge` denies `WORKSPACE:<scope>` a predictable
baseline meaning (see [Defaults](#defaults)).

### Overriding the target field's collection merge strategy

`<strategy>` could specify a collection merge strategy (`append`, `prepend`,
`deep_merge`, and so on).
Because those strategies apply only to specific collection types and not to
sections or scalars, a strategy's validity would depend on the type of the
target `<scope>`.
By contrast, `merge`, `replace`, and `keep` operate on an entire partial and are
valid for every scope.
Config files that need a specific collection strategy can declare it in the file
itself using the `{ value, strategy }` wrapper.

### Dedicated CLI flag

Adding a separate `--import <path>` flag would split the ordered `--cfg`
directive stream; [RFD 038] rejected `--config-base` for the same reason.

### Live tracking of workspace paths

T-0ez94ae proposes letting a conversation subscribe a config path to live
workspace updates.
A scoped source performs a one-time import into the conversation's config delta
stream, so T-0ez94ae remains a separate feature.

## Non-Goals

- **Scopes on `key=value` and JSON directives**, which already specify their
  target paths.
- **`NONE:<scope>`.** Clearing a single path back to program defaults is already
  expressed as `--cfg <path>:=null`.
- **Addressing individual list elements in `<scope>`.**
- **Scoped entries in a config file's `extends` list.**
- **Conversation IDs as config sources.** If `--cfg` adds conversation ID
  sources later, they will accept the same `<scope>` and `<strategy>` suffixes.
- **Automatically importing cross-referenced entries.** A tool's MCP server or
  command plugin entry must be imported explicitly.

## Risks and Open Questions

### Overloaded `merge` terminology

Map fields support a per-field `merge` strategy (meaning shallow map merge),
whereas the directive strategy `merge` means "combine each field using its
declared merge strategy" (while `replace` and `keep` match their per-field
counterparts).
This RFD retains `merge` because `docs/configuration.md` already uses the term
for combining config layers, though a distinct name such as `layer` could avoid
the overlap.
Because the strategy name becomes part of the CLI contract once shipped, this
choice must be finalized before Phase 2.

### Cross-subtree references

It is not yet verified whether config validation rejects an enabled tool whose
MCP server is missing from `providers.mcp`.
If validation does not check this today, a scoped import could produce a config
that passes validation and fails only when the tool starts.
Config validation should reject missing server references and suggest `-c
WORKSPACE:providers.mcp.<server>` in the error message; that check belongs in
general config validation rather than scoped-source parsing.

Command plugin entries under `plugins.command.<plugin>` are optional: a
plugin-served tool without a matching entry runs under the `'*'` policy with
empty options.

### Implementing `PartialAppConfig::retain`

Whereas `unset` reuses path assignment with a `null` value and requires no
per-type code, `retain` has no assignment equivalent.
It can be implemented either via typed dispatch across each partial struct or by
filtering the partial's serialized JSON representation (which `base_config.json`
already round-trips).
Filtering the serialized form is the smaller change, provided it handles the
flattened `conversation.tools` map and map keys containing dots; both cases must
be tested before selecting that approach.

### Incomplete base partials

Because `WORKSPACE:<scope>` reads the invocation's base partial rather than a
finalized `AppConfig`, it works even in workspaces that rely on explicit `--cfg`
arguments to supply required fields.
Under `replace`, any field unset in the base partial is cleared in the
conversation and falls back to the binary's compiled-in default, matching what a
newly created conversation receives.
The Phase 2 property test verifies this invariant.

## Implementation Plan

### Phase 1: Grammar, `<scope>`, and `merge` for file sources

- Extend `KeyValueOrPath` to parse `<scope>` and `<strategy>` suffixes and
  reject invalid forms.
- Add `PartialAppConfig::retain(path)` in `jp_config`.
- Update `resolve_cfg_args` to narrow each resolved file to `<scope>` and ignore
  `loader.reset` on scoped directives.
- Emit stderr diagnostics when a source contains no values at `<scope>`.
- Document the suffix syntax in `docs/configuration.md`.
- Add tests covering every row of the grammar table, verifying that
  `dev:conversation.tools` applies only the tool settings from `dev` and its
  `extends` targets, and verifying that a name resolving across multiple config
  roots is narrowed in each root.

This phase is independent of [RFD 141] and can merge on its own.

### Phase 2: `replace`, `keep`, and `WORKSPACE` as a source

- Update `apply_cfg_args` to apply the `merge`, `replace`, and `keep`
  strategies.
- Parse scoped `WORKSPACE` directives into a directive variant that
  `config_reset()` does not treat as a full reset, while still rejecting it
  alongside `NONE`.
- Ensure `keep` respects the conversation's cleared paths, and update
  `template.values` to gap-fill per key in `FillDefaults`.
- Add tests verifying the `WORKSPACE:<scope>` equivalence property, confirming
  that `WORKSPACE::keep` imports a label rule and an MCP server present only in
  config files, checking that cleared fields remain cleared under `keep`, and
  exercising a plugin `query` request with `cfg =
  ["WORKSPACE:conversation.labels"]`.

This phase depends on Phase 1 and on the single resolver from [RFD 141]
(T-26tkx5h), and ships in the same release as [RFD 141] so `-c WORKSPACE::keep`
is available when implicit gap-filling is removed.

### Phase 3: `jp config set`

Route `jp config set --id` through the shared resolver so it accepts scoped
directives, and allow scoped file sources with `merge` when targeting a config
file.

This phase depends on Phase 2.

### Phase 4: Claims integration

Implement the rules in [Claims and revert](#claims-and-revert) alongside or
after Phases 2 and 4 of [RFD 070], whichever lands later.

## References

- [RFD 008] (Ordered Tool Directives): left-to-right `--cfg` directive
  processing.
- [RFD 035] (Multi-Root Config Load Path Resolution): how `--cfg <name>`
  resolves across multiple config roots.
- [RFD 038] (Config Reset Keywords): defines `WORKSPACE`, `NONE`, and
  `loader.reset`.
- [RFD 070] (Negative Config Deltas): defines per-field claims, source identity,
  and `-C`.
- [RFD 072] (Command Plugin System): defines the `query` request and its `cfg`
  list.
- [RFD 079] (Config Sources and Load Order): defines the base partial.
- `crates/jp_cli/src/lib.rs`: `KeyValueOrPath` and its parser.
- `crates/jp_cli/src/config_pipeline.rs`: `resolve_cfg_args` and
  `apply_cfg_args`.
- `crates/jp_config/src/lib.rs`: `PartialAppConfig::unset` and
  `resolve_model_aliases`.
- `crates/jp_config/src/fill.rs`: `FillDefaults`.

[RFD 008]: 008-ordered-tool-directives.md
[RFD 035]: 035-multi-root-config-load-path-resolution.md
[RFD 038]: 038-config-reset-keywords.md
[RFD 070]: 070-negative-config-deltas.md
[RFD 072]: 072-command-plugin-system.md
[RFD 079]: 079-config-sources-and-load-order.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 163]: 163-config-section-for-run-settings.md
