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

Decisions made while implementing, for the points the description left open, and
where the result departs from the proposal.

**Three actions instead of two levels.** `[config.unknown_fields]` holds
`default = "error" | "notify" | "ignore"` and `overrides`, a table from a
dot-delimited path to one of those actions.
`notify` is the default: the key is ignored and named on stderr.
`ignore` skips it without a notice, and `error` fails the load.
Every unknown key is logged at `warn`, whatever its action.
An override covers the key it names and every key below it, and `*` stands for
one segment.
The most specific entry covering a key decides: the longest path, then the one
with fewer `*`, then the one set last, across layers too.
An `error` entry whose path names nothing this JP knows is almost always a typo,
and is named on stderr as `Unknown override:
config.unknown_fields.overrides."…"`.
A path through a strategy wrapper (`{ value, strategy }`) is reported without
the wrapper's `value` segment, so one override covers both spellings.

**No type is strict while it is parsed.** The proposal kept `PolicySpec` and the
tool access rules strict whatever the setting.
They are not, and the checklist item for marking them was removed.
A key that fails in serde or in `assign` fails before the settings are read, so
no override could reach it, and an older JP could never load a tool option a
newer JP added.
Every config type parses leniently, and one check after the layers merge decides
what becomes of a key.
A tool's settings, its access rules, and a compaction policy table take
`default` like any other key.

**Rejecting by default is an override JP supplies.**
`#[config(schema_deny_unknown_fields)]` sets `StructType::deny_unknown_fields`
in the schema and changes nothing about parsing.
`jp_config::unknown::check` treats every path such a type sits at as an `error`
entry the user did not write, ranked by the same rule: an override at least as
long as the path relaxes it, and a shorter one or `default` does not.
Marked: `CommandPluginConfig`, `CommandPluginDefaultsConfig`, and `StdioConfig`,
where a misspelled `run` or `checksum` runs a binary the configuration meant to
refuse or to verify.

**Where the settings are read.** They are ordinary config fields, read from the
merged files + env + `--cfg` layers after they load.
No raw-layer extraction or environment variable is needed: an unknown key never
fails a load, so the decision can wait until the layers are merged.
`ConfigPipeline::check_unknown_fields` makes it once per run.

**Can a later layer relax it?** Yes, by normal precedence.
`--cfg config.unknown_fields.default=notify` is the one-run escape hatch.
The section is a setting of each run, not of a conversation: listed in
`LOAD_TIME_ONLY`, never in a delta, and a conversation's stored config does not
supply it.
`jp config set --id` and a query draft's config block refuse it with
`"config.unknown_fields.default" is a global configuration field and cannot be
embedded in a conversation`.
A query a plugin host starts, new or continuing, reads the section from the
config files, the environment, and the request's own `cfg`, never from the
conversation's stored copy.
The host's own invocation `--cfg` does not apply to those queries, for this
section or any other (T-24a2j5s).

**`--cfg` and `JP_CFG_*`.** `AssignKeyValue::assign` takes a `&mut UnknownKeys`.
The arm that matches no field calls `missing_key(&kv, unknown)`, which records
the key and returns `Ok`, so the rest of the pair is assigned in the same pass.
A table deserialized whole (`assistant.model.id:={...}`) is walked against its
own type's schema, since no key-value arm sees its keys.
`KvKey` records each segment `assign` consumes, so a key from `JP_CFG_*` is
reported as a path, split wherever a field name ended a segment.
Only what follows the last recognized segment stays in one piece, and an
override covers it under any split of that piece on `_`.
`assign_strict` fails on the first unknown key, for callers with no settings to
apply.
`jp config set` refuses an unknown key whatever the settings say: it would
otherwise report a value as set that it did not write.

**A dotted key reads as a table does.** Whether a `--cfg` or `JP_CFG_*` key is
unknown depends on the schema, not on the shape a layer gave the value.
A key naming a field of a value's full form, assigned to its short form,
replaces the short form with the table, as a table written over it in a later
file does (`assign_switching_form`), so the check before a conversation is
chosen agrees with the configuration the run uses.
A key no field accepts never changes the value.
Half a required pair, such as `assistant.model.id.provider` alone, fails only
when the configuration is built, with a message naming the half that was set and
the field to add (`ConfigError::MissingSibling`).

**File-only keys.** `extends` and `loader` describe the file that declares them
and are acted on while it loads, so an assignment naming one is an error
whatever the settings say: `extends: can only be set in a config file`.
Without an error of their own (`KvAssignmentErrorKind::FileOnly`) the two would
be reported as unknown keys, although a file may set them, and `--cfg
loader.reset=none` would be a notice where it was a failure before this change.

**`assignment.rs` no longer names `AppConfig`.** The `known_keys` list
`missing_key` computed from `AppConfig::fields()` had no reader and is gone, and
the schema walk moved to `jp_config::strip`, which takes any schema.
An unknown key is reported through `UnknownKeys` instead of an error's type, and
nothing in the trait's contract names the root config type.
A config type in a crate of its own needs both.
It also needs `missing_key` and the `KvAssignment` helpers to be public, and
they are `pub(crate)`.

**One read per file.** The `extends` walk reads each config file once, and the
same contents feed the `extends` lookup, the unknown-key scan, and the typed
load, so all three see the same revision of a file saved during the load.

**The query editor.** The config block of a query draft is checked like a file.
A rejected key reopens the editor with the reason; a notified one is named once
the editor closes.
A kept draft whose block holds an unknown key is shown as written, since
rendering it again from the fields JP read would delete the key.

**Stored data.** `jp_conversation::compat` strips a stored config's unknown keys
whatever the settings say.
A stored compaction still rejects a policy table holding a key that is not an
option, through `deserialize_rejecting_unknown_options`.

**Plugin hosts.** A host that reads the configuration again names a notified key
once per run (`UnknownFieldNotices`).
A rejected key fails that read, and the host keeps the configuration it had.

**Vocabularies.** `Vocabulary` carries the entry fields it does not read
(`Vocabulary::unknown_fields()`) rather than `from_value` returning a pair, so
`ticket::check::report` and the wiki check reach them without a signature
change.
`jp ticket` and `jp wiki` hold those fields to the host's `default` and
`overrides` through `doc::unknown::UnknownFields`, in every command, whether or
not it reads the vocabulary.
`jp rfd` does the same for the ticket vocabulary in the commands that file a
tracking ticket.
A tool call is not held to the settings and reads the vocabulary as declared.
The host ignores what a plugin prints during a tool call, so all a call can say
is its outcome, which the assistant reads, and a configuration problem is the
user's to act on.
A plugin run that ends in an error is also reported to the assistant as a call
JP lost, with the reason only in the log (T-229vp8c).
The paths JP rejects by default come from its own schema, so they do not apply
to a plugin's fields.
`jp ticket check` and `jp wiki check` report those fields whatever the settings
say.
Every other key in a plugin's `options` is still dropped without a notice.
T-222tnmg replaces the plugin-side check with a schema the plugin declares and
the host checks before the plugin runs, which is what covers tool calls.
