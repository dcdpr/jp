# Warn on unknown config fields instead of rejecting them

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-12
- **Label**: package=jp_config
- **Label**: package=jp_label
- **Label**: package=schematic
- **Label**: type=enhancement

A configuration written for a newer JP fails to load in an older one.
`#[derive(Config)]` types reject unknown fields by default: `schematic_macros`
emits `deny_unknown_fields` unless a type opts out with `allow_unknown_fields`
(`ToolsConfig`, `ModelConfig`, and `ParametersConfig` do).
A plugin's label vocabulary does the same (`jp_label::vocabulary::Entry`), so
adding a vocabulary field such as `type` (T-1hva7bz) breaks every plugin binary
not rebuilt with it.

The opposite default has the opposite cost: a typo such as `max_retires = 3`
loads without complaint.
Neither default suits every user, so make it a setting.

## Proposal

A config loading strictness setting, with two levels:

- **Lenient (default).** An unknown field is dropped with a warning that names
  its path and the file or flag it came from.
  A configuration targeting a newer JP still loads.
- **Strict.** An unknown field is an error, so a typo is caught where it is
  made.
  Fields from a newer JP version also fail unless their paths are explicitly
  allowed, letting strict users opt into newer fields before upgrading.

Some types remain strict regardless of the setting, because ignoring a
misspelled key would widen permissions rather than narrow them.
`PolicySpec` rejects unknown keys for this reason: ignoring a typo like `oer =
"1MB"` (for `over = "1MB"`) applies the policy to every item instead of only
large ones.
Tool access rules are in the same position.
The config schema marks these types, and both levels reject unknown fields
inside them.

Sketch, names to be settled:

```toml
[config]
unknown_fields = "warn"   # or "error"
allow_unknown = ["providers.llm.newprovider"]
```

## Design notes

- **Detection stays out of the type tree.** The `#[derive(Config)]` types accept
  unknown fields, and the loader (`jp_config::util` for files, the `--cfg`
  parser, `JP_CFG_*`) detects unknown keys when reading a partial and returns
  their paths for the CLI to warn on or reject.
  The schema walk in `jp_conversation::compat` (`strip_unknown_fields`) already
  finds unknown paths for stored conversation configs; reuse it rather than
  adding `serde_ignored`.
  Keys captured by an intentional catch-all map, such as
  `ParametersConfig::other`, are not treated as unknown.
- **The strict marker** replaces `allow_unknown_fields` in `schematic_macros`:
  types are lenient unless marked, the inverse of today.
- **Where the setting is read.** Because the setting governs how config layers
  are loaded, it must be extracted from the raw layers before validation or read
  from an environment variable.
  Decide which mechanism to use and whether a later layer can relax a strict
  setting from an earlier layer.
- **Stored conversation config** keeps its own recovery in
  `jp_conversation::compat`: a conversation written by a newer JP has to load
  whatever the setting says.
- **Vocabularies.** `Vocabulary::from_value` returns its unknown fields
  alongside the vocabulary.
  Writes follow the setting; `jp ticket check` and `jp wiki check` always report
  them, so CI stays strict.
  This is the split T-1ah5z7x proposes for undeclared labels.

## Out of scope

- `jp_plugin` protocol messages, which also deny unknown fields: a wire contract
  between host and plugin is a separate decision.

- `comfort` and `qual` configuration: standalone tools, not JP config.

- [x] `#[derive(Config)]` types accept unknown fields unless marked strict

- [x] Unknown keys from files, `--cfg`, and `JP_CFG_*` warn with path and source

- [x] Strict level errors on unknown keys, except allowed paths

- [x] `Vocabulary` returns unknown fields; plugins follow the setting on write,
      `check` reports them

- [x] Tests that pin rejection are updated, such as
      `fan_out_rejects_an_unknown_field`

## Comments

-----

- **From**: jp
- **Date**: 2026-12-07T14:25:05Z

Implementation decisions for the open points in the description, and where the
implementation departs from the proposal.

### Three actions instead of two levels

`[config.unknown_fields]` holds `default = "error" | "notify" | "ignore"` and
`overrides`, a table mapping dot-delimited paths to one of those actions.
`notify` is the default: unknown keys are ignored and reported on stderr.
`ignore` skips them silently, and `error` fails loading.
Every unknown key is logged at `warn` regardless of its action.
An override matches the named key and all keys beneath it, and `*` matches any
single segment.
The most specific matching entry wins: longest path first, then fewest `*`
segments, then the entry set last (including across layers).
If an `error` override path does not match any known configuration key, JP warns
on stderr with `Unknown override: config.unknown_fields.overrides."…"`.
Paths through a `{ value, strategy }` wrapper omit the `value` segment so one
override covers both spellings.

### Lenient parsing for all config types

The proposal kept `PolicySpec` and tool access rules strict during parsing.
Instead, every config type parses leniently and the checklist item for marking
them was removed.
Rejecting a key inside serde or `assign` fails before `config.unknown_fields` is
read, so no override could relax it and an older JP could never load a tool
option added in a newer version.
A single post-merge check evaluates all unknown keys, and tool settings, access
rules, and compaction policy tables follow `default` like any other key.

### Default rejection via schema marker

`#[config(schema_deny_unknown_fields)]` sets `StructType::deny_unknown_fields`
in the schema without changing deserialization.
`jp_config::unknown::check` adds an implicit `error` override for every path
where a marked type appears, ranked by the same specificity rules: a user
override at least as specific relaxes it, while a shorter prefix or `default`
does not.
Marked types are `CommandPluginConfig`, `CommandPluginDefaultsConfig`, and
`StdioConfig`, where a misspelled `run` or `checksum` could execute a binary the
configuration meant to deny or verify.

### Where the settings are read

`[config.unknown_fields]` consists of ordinary config fields read from the
merged files + env + `--cfg` layers after loading.
Because unknown keys never fail during parsing, no raw-layer extraction or
separate environment variable is needed; `ConfigPipeline::check_unknown_fields`
runs once per invocation.

### Precedence and conversation isolation

Later layers can relax or tighten the policy through normal precedence, so
`--cfg config.unknown_fields.default=notify` acts as a one-run escape hatch.
The `[config]` section applies per run rather than per conversation: it is
listed in `LOAD_TIME_ONLY`, omitted from deltas, and never supplied by a
conversation's stored config.
`jp config set --id` and the query editor's config block reject it with
`"config.unknown_fields.default" is a global configuration field and cannot be
embedded in a conversation`.
Queries started by a plugin host (new or continuing) read `[config]` from the
config files, the environment, and the request's own `cfg`, never from the
conversation's stored copy.
The host's invocation `--cfg` does not apply to those queries (T-24a2j5s).

### `--cfg` and `JP_CFG_*`

`AssignKeyValue::assign` takes `&mut UnknownKeys`.
Unmatched arms call `missing_key(&kv, unknown)`, which records the key and
returns `Ok(())` so valid sibling keys in the same assignment still apply.
Tables deserialized whole (`assistant.model.id:={...}`) are walked against their
type's schema because they bypass per-field dispatch.
`KvKey` records each traversed segment so `JP_CFG_*` keys are reported as dotted
paths split at recognized field boundaries.
Only the unrecognized remainder stays as one segment, and overrides match it
under any `_`-delimited split.
`assign_strict` fails on the first unknown key for callers without
`config.unknown_fields`.
`jp config set` always rejects unknown keys so it never reports success for a
key it did not write.

### Dotted assignments match table semantics

Whether a `--cfg` or `JP_CFG_*` key is unknown depends on the schema rather than
the shorthand form in a lower layer.
Assigning a full-form field onto a shorthand replaces the shorthand with the
full table (`assign_switching_form`), matching config-file layering so the
pre-conversation check agrees with the resolved configuration.
Unrecognized keys never promote a shorthand.
A partial required pair, such as `assistant.model.id.provider` without `name`,
fails at build time and names both the set field and the missing field
(`ConfigError::MissingSibling`).

### File-only keys

`extends`, `inherit`, and `config_load_paths` apply to the declaring file at
load time, so `--cfg` and `JP_CFG_*` assignments targeting them fail with
`inherit: can only be set in a config file` regardless of
`config.unknown_fields`.
Using a dedicated error (`KvAssignmentErrorKind::FileOnly`) prevents them from
being reported as unknown keys, although a file may set them.
`jp config set` writes them to a file (`PartialAppConfig::assign_to_file`).
`[loader] reset` was removed, so a leftover `[loader]` section is an unknown key
like any other.

### Decoupling `assignment.rs` from `AppConfig`

The unused `known_keys` list computed from `AppConfig::fields()` in
`missing_key` was removed, and schema stripping moved to `jp_config::strip`,
which accepts any schema.
Unknown keys are now reported via `UnknownKeys` instead of an error variant, so
nothing in `AssignKeyValue` references `AppConfig`.
`missing_key` and the `KvAssignment` helpers remain `pub(crate)` for now and
would need to become public before config types can live in separate crates.

### One read per file

The `extends` walk reads each config file once and reuses that content for
`extends` resolution, unknown-key scanning, and typed loading, so all three see
the same revision if a file is modified concurrently.

### The query editor

The query draft config block is checked like a config file.
Rejected keys reopen the editor with an inline error banner; notified keys are
reported on stderr after the editor closes.
Saved drafts containing unknown keys are preserved verbatim on reopen so
re-rendering from the deserialized partial does not delete them.

### Stored data

`jp_conversation::compat` strips unknown keys from stored configs regardless of
`config.unknown_fields`.
Stored compactions still reject unknown policy table options via
`deserialize_rejecting_unknown_options`.

### Plugin hosts

Plugin hosts deduplicate notified keys per process via `UnknownFieldNotices`.
Rejected keys fail config reloads so the host retains its previous
configuration.

### Label vocabularies

`Vocabulary` stores unrecognized entry fields (`Vocabulary::unknown_fields()`)
rather than changing `from_value`'s return type, so `ticket::check::report` and
the wiki checker access them without a signature change.
`jp ticket` and `jp wiki` evaluate those fields against `default` and
`overrides` via `doc::unknown::UnknownFields` in every command except `check`.
`jp rfd` does the same for the ticket vocabulary when filing a tracking ticket.
Tool calls ignore `config.unknown_fields` and read the vocabulary as declared:
the host ignores plugin output during tool calls, so only the tool outcome
reaches the assistant, and configuration errors are for the user to fix.
Failing plugin tool calls are currently reported to the assistant as lost calls,
with the reason logged only at `warn` (T-229vp8c).
JP's default-rejection paths come from `AppConfig`'s schema and do not apply to
plugin options.
`jp ticket check` and `jp wiki check` always report unrecognized vocabulary
fields regardless of `config.unknown_fields`.
Other unrecognized keys in plugin `options` are still ignored silently until
T-222tnmg adds plugin-declared option schemas checked by the host before
execution.
