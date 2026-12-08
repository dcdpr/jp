# RFD 141: Conversations Resolve from Their Stored Config

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-27
- **Required by**: [RFD 142]
- **Summary**: Existing conversations resolve from their stored config and the
  invocation's directives; config files and environment do not fill gaps.

## Summary

An existing conversation resolves its configuration from its stored config, the
current invocation's `--cfg` directives, and that invocation's CLI flags.
Config files and environment variables are read only when creating a
conversation or when a `--cfg` directive names them; they are not layered under
an existing conversation.

## Context

### Intended rule

[RFD 038] states that a continuing conversation "starts from the stream's
current config state".
[RFD 070] states that "editing the workspace config does not change how an
existing conversation resolves", and designates `--cfg=WORKSPACE` as the
explicit way to adopt the current workspace config.

### Current behavior

On every `jp query`, JP loads its config from files and environment ([RFD 079]):
the user-global, workspace, `.jp.toml`, and user-workspace config files with
their `extends` trees, merged in that order, with `JP_CFG_*` environment
variables applied on top.
A new conversation starts from the config loaded from files and environment, and
`--cfg=WORKSPACE` resets a conversation to it.
For an existing conversation, `ConfigPipeline::partial_with_conversation`
gap-fills the conversation's resolved config from it via
`FillDefaults::fill_from`.
The conversation keeps its existing values, and the fill supplies any missing
fields or map keys:

| Value                                                                                                                                         | Follows config files | Why                                                                                                                                                                                                                               |
| --------------------------------------------------------------------------------------------------------------------------------------------- | -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A field that holds a value                                                                                                                    | No                   | The fill writes only to a field without a value. The stored config is a resolved `AppConfig`, in which program defaults are written out as values.                                                                                |
| A field without a value, such as `assistant.name` when nothing sets it                                                                        | Yes                  | The field takes the value the config files or `JP_CFG_*` variables give it at that turn, unless the conversation cleared it.                                                                                                      |
| A list, such as `conversation.attachments`                                                                                                    | No                   | The fill keeps a list whole, even an empty one: the list is already the merged result of the same files, so merging them in again repeats its elements ([#1104]). Unlike a map entry, a list element has no key to fill by. |
| A map keyed by user-chosen names: `conversation.tools`, `providers.mcp`, `providers.llm.aliases`, `plugins.command`, or `conversation.labels` | New keys only        | `fill_map` inserts each key the config files hold and the conversation lacks, and keeps an entry the conversation already holds whole.                                                                                            |

`template.values` is a map of the same kind that the fill keeps as stored,
because it does not go through `fill_map`.

This has three consequences:

- **Workspace edits alter active conversations.** Because this repository's
  `.jp/config.toml` extends `mcp/tools/**/*.toml`, adding a new tool file
  exposes that tool to every existing conversation on its next turn.
  A `git pull` or branch switch changes which tools an existing conversation
  offers the assistant.
- **Filled values are persisted as user deltas.** `turn_config_delta` diffs the
  stored config against the filled config and appends the difference as an
  `Apply` config delta, indistinguishable from an explicit `--cfg` directive.
- **Turns resolve differently by entry point.** When a command plugin delegates
  a turn ([RFD 072]), `plugin::dispatch::conversation_config` resolves from the
  stored config alone.
  The same conversation receives different tools through `jp query` than through
  a plugin host.

### How this evolved

No single change introduced the fill as a deliberate design:

- [#250] introduced the stored config snapshot and deltas, and [#257] layered
  the snapshot over freshly loaded config files so any value missing from the
  snapshot came from disk.
- [#1104] replaced that merge with a fill to prevent `append` lists from
  doubling on every turn, while filling maps per key so new map entries kept
  arriving as they had under the merge.
- [#1131] preserved per-key filling when maps gained merge strategies, and
  [#1133] extended it to label rules.
- [#1160] prevented the fill from restoring fields a conversation had explicitly
  cleared.

Each change fixed an isolated bug: maps moved toward tracking config files while
cleared fields moved away from them, leaving the effective rule dependent on
each field's value type.

## Decision

### Existing conversations resolve from stored state

For a continuing or forked conversation, a turn resolves its configuration from:

1. The conversation's base config with its config deltas folded on top.
2. The current invocation's `--cfg` directives, applied from left to right ([RFD
   008]).
3. The current invocation's CLI flags.

Config files and environment variables contribute no values.

### What config files and environment variables are used for

`jp query` reads config files and environment variables at the start of every
run, unless `--cfg=NONE` skips them ([RFD 038]).
The config loaded from them is used for:

- Creating a conversation, which starts from it.
- Resolving `--cfg <name>` against its `config_load_paths` ([RFD 079]).
- Resetting a conversation to it via `--cfg=WORKSPACE` ([RFD 038]).
- Reading `conversation.default_id` before a conversation is selected.
- Repairing a stored config that cannot finalize on its own
  (`Workspace::set_fallback_config`).

Commands that do not load a conversation's config are unaffected.

### Environment variables

`JP_CFG_*` environment variables are loaded together with the config files.
They apply when creating a conversation and when resetting via
`--cfg=WORKSPACE`, and do not override an existing conversation.

### Name resolution against the conversation

`--model <alias>` and `--tool <name>` resolve the name against the
conversation's config after applying the current invocation's `--cfg`
directives.
Referencing a name absent from the conversation's config is an error that names
the `--cfg` directive needed to import it.

### Single resolver

`jp query` and a plugin host's delegated turns compute a turn's config and
record its config delta through a single shared function.
That function accepts the conversation stream, the `--cfg` directive list, and
the config loaded from files and environment (used only as listed above).

Currently, `plugin::dispatch::conversation_config` passes the conversation's
stored config in its place.
As a result, `WORKSPACE` in a plugin's `cfg` list resets a conversation to its
own stored config, and `--cfg <name>` reads `config_load_paths` from the stored
config even though `list_configs` lists names from the host's own config.
Passing the config loaded from files and environment to the shared resolver
fixes both discrepancies.

## Consequences

### What gets simpler

- The resolution rule is uniform and independent of field type, fulfilling [RFD
  070]'s guarantee that storing a resolved `AppConfig` "enforces pinning by
  construction".
- Every `Apply` delta originates from an explicit directive in the invocation
  that wrote it, as required by [RFD 070]'s claim attribution.
- Turns resolve identically whether invoked from `jp query` or delegated from a
  plugin host.
- A conversation's tools and MCP servers change only when the user explicitly
  changes them.
- `partial_with_conversation` drops the `FillDefaults` step and the
  cleared-paths parameter that prevented config files from refilling cleared
  fields.
  `FillDefaults` remains for program defaults and fallback config repair.

### What gets harder

- **Config file additions do not propagate automatically.** A tool, MCP server,
  model alias, command plugin entry, or label rule added to config files after a
  conversation was created is absent from that conversation.
  Users can import additions with `--cfg <file>` when the addition lives in its
  own file, or reset with `--cfg=WORKSPACE` at the cost of discarding the
  conversation's accumulated config.
  Importing a subset of the workspace config is out of scope for this RFD.
- **`--cfg <persona>` can fail on older conversations.** If a persona enables a
  tool defined in workspace config files after the conversation was created, the
  resulting tool entry lacks its required `source` field and fails validation.
  The validation error must name the missing tool and the `--cfg` directive that
  supplies its definition.
- **Trust settings remain pinned as stored.** Adding `plugins.command.'*'.run =
  "deny"` or updating a checksum in a config file does not affect existing
  conversations.
  Entries already present in a conversation were already pinned (as asserted by
  `a_conversation_keeps_the_default_plugin_policy_it_was_created_under`); under
  this decision, entries added to config files later do not reach existing
  conversations either.
  Checksum mismatch errors must point to the conversation's config in addition
  to the config file.
- **Unset optional fields do not track config files**, and `JP_CFG_*`
  environment variables do not fill them.

> [!TIP]
> [RFD 142] introduces scoped config sources to import additions selectively.
> `--cfg WORKSPACE:conversation.tools.<name>` imports a single entry from the
> workspace config, and `--cfg WORKSPACE::keep` adds every entry present in the
> workspace that the conversation lacks.

### Migration

- Stored conversation data requires no migration.
  Because every `jp query` turn persisted filled values as a config delta, each
  existing conversation's stored config already contains everything the fill
  supplied up through its last turn.
  Subsequent turns simply stop pulling in new values from disk.
- Because this removes user-visible behavior, it ships as a breaking change in
  the changelog.
- Two tests that assert per-key map filling
  (`a_workspace_label_reaches_an_existing_conversation` and
  `conversation_layer_keeps_a_server_only_the_file_layer_has`) are replaced by
  tests asserting the opposite.

## Alternatives

### Stop filling maps only

Storing each map with a `replace` strategy prevents new map keys from arriving,
while optional scalar fields continue to track config files and the resolution
rule remains dependent on field type.

### Keep the fill and document it

Amending [RFD 038] and [RFD 070] to document the fill (and adding it to the
plugin host) leaves the resolution rule dependent on value type, continues
recording unrequested file contents as config deltas, and allows workspace edits
to alter active conversations.

### Layer environment variables above the conversation

Applying `JP_CFG_*` variables over the stored config on every turn would record
their values into every conversation they touch, so an environment variable
exported in a shell profile would silently rewrite existing conversations.

### Resolve command-line names against config files

Resolving `--model <alias>` against the config loaded from files and environment
would let an existing conversation use an alias added to a config file after the
conversation was created, but the same alias would resolve differently when
loaded as `assistant.model.id` via `--cfg <file>`, which resolves against the
conversation's config.

## Implementation Plan

### Phase 1: Single resolver without gap-filling

- Remove the fill from config files and environment variables, and the
  cleared-paths parameter, from `ConfigPipeline::partial_with_conversation`.
- Consolidate turn config resolution and delta recording into a single function
  that takes the conversation stream, the directive list, and the config loaded
  from files and environment, and call it from both `jp query` and
  `plugin::dispatch`.
- Invert the two per-key map fill tests.
- Add tests verifying that a tool defined only in config files, an unset
  optional field, and a `JP_CFG_*` environment variable do not reach an existing
  conversation; that a plugin `query` with `cfg = ["WORKSPACE"]` resets to the
  config loaded from files and environment; and that a persona enabling an
  undefined tool fails with an error naming the tool.

This phase can be reviewed and merged independently.

### Phase 2: Error messages and documentation

- Update errors for unknown `--tool` names, unknown model aliases, tool entries
  missing `source`, and plugin checksum mismatches to state whether the entry is
  missing or pinned in the conversation's config, and to name the `--cfg`
  directive that updates it.
- Update `docs/configuration.md` (Conversation Configuration), step 12 of [RFD
  079], and the "Conversations Pin Their Config" section of
  `.jp/config/knowledge/jp-config.toml` to reflect the new rule.

This phase depends on Phase 1.

## References

- [RFD 038] (Config Reset Keywords): defines `WORKSPACE` and the starting config
  of a continuing conversation.
- [RFD 070] (Negative Config Deltas): states the pinning constraint and defines
  per-field claims.
- [RFD 072] (Command Plugin System): defines the `query` message that delegates
  a turn to the host.
- [RFD 079] (Config Sources and Load Order): defines how config files and
  environment variables are loaded, and names the result the base partial; step
  12 of its load sequence changes under this decision.
- `crates/jp_cli/src/config_pipeline.rs`:
  `ConfigPipeline::partial_with_conversation`.
- `crates/jp_cli/src/cmd/query/config.rs`: `conversation_config` and
  `turn_config_delta`.
- `crates/jp_cli/src/cmd/plugin/dispatch.rs`: `conversation_config` for
  delegated turns.
- `crates/jp_config/src/fill.rs`: `FillDefaults` and `fill_map`.

[#1104]: https://github.com/dcdpr/jp/pull/1104
[#1131]: https://github.com/dcdpr/jp/pull/1131
[#1133]: https://github.com/dcdpr/jp/pull/1133
[#1160]: https://github.com/dcdpr/jp/pull/1160
[#250]: https://github.com/dcdpr/jp/pull/250
[#257]: https://github.com/dcdpr/jp/pull/257
[RFD 008]: 008-ordered-tool-directives.md
[RFD 038]: 038-config-reset-keywords.md
[RFD 070]: 070-negative-config-deltas.md
[RFD 072]: 072-command-plugin-system.md
[RFD 079]: 079-config-sources-and-load-order.md
[RFD 142]: 142-scoped-config-sources.md
