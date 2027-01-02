# RFD 162: Config Keys Are Decided by the Schema

- **Status**: Accepted
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-23
- **Required by**: [RFD 164], [RFD 163]
- **Summary**: Decides known config keys from the schema alone, before typed
  code runs, and requires dotted assignments to match file tables.

## Summary

Whether a configuration key is known depends on the configuration schema and the
key, and on nothing else.
One walk of the input against the schema makes that decision for every
configuration source, and removes unknown keys before typed parsing runs.
For every path defined in the schema, a dotted assignment (`--cfg a.b.c=v` or
`JP_CFG_A_B_C=v`) resolves to the same configuration as the same table in a
config file.

## Context

### Three mechanisms decide whether a key is known

JP reads configuration from config files, `--cfg` arguments, `JP_CFG_*`
environment variables, the configuration block of a query draft, and the config
stored with a conversation.
Which keys those sources accept is decided in three places:

| Source                                                                            | Decided by                                                                                                                | Unknown key behavior     |
| --------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| A config file, a file passed to `--cfg`, the configuration block of a query draft | serde: every `#[derive(Config)]` type rejects unknown fields unless it is marked `allow_unknown_fields`                   | Fails the whole load     |
| A `--cfg` assignment or JSON object, a `JP_CFG_*` variable                        | The match arms of about 90 `AssignKeyValue::assign` implementations, and serde for a value that a type deserializes whole | Fails with `unknown key` |
| A stored conversation config                                                      | A walk of the raw value against the `AppConfig` schema in `jp_conversation::compat`, before typed parsing                 | Removed and logged       |

The schema and both parsers are derived from the same Rust types, so they
usually agree.
Nothing enforces agreement, and the `assign` implementations differ from serde
and the schema walk in two ways.

### Assignment validity depends on the existing value

`--cfg conversation.labels.stage.run=allow` fails with `unknown key` when an
earlier layer wrote the label as `stage = "review"` or as a list, because the
match arm for a string or list label does not handle `run`.
The same table in a later config file is accepted:

```toml
[conversation.labels.stage]
run = "allow"
```

`provider` assigned to a model written as an alias, a field assigned to a prompt
section written as a string, and a field assigned to an example written as a
string all fail the same way.
In each case the schema defines the key, yet whether `assign` accepts it depends
on the form written by an earlier layer.

### An environment key is split by the code that consumes it

An environment variable separates path segments with `_`, which also occurs
inside names.
Each `assign` arm splits the key as it consumes it, and a map takes its entry
name up to the first `_`.
As a result, `JP_CFG_CONVERSATION_TOOLS_FS_READ_FILE_ENABLE=false` parses `fs`
as the tool name and fails on `read_file_enable` (T-1z6a7kx).

The test
`every_key_is_assigned_the_same_from_the_environment_and_the_command_line`
compares the two spellings for every path `AppConfig::fields()` lists.
That list names each map once, so the test never assigns a key inside a map
entry.

### A key that moved is handled per source

`plugins.shutdown_timeout_secs` moved to
`plugins.command.*.shutdown_timeout_secs`.
Each source treats the old key differently:

| Source                                      | Handling of the old key                                                                                    |
| ------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| A config file                               | Fails as an unknown field, with no mention of the new path                                                 |
| A `--cfg` assignment or `JP_CFG_*` variable | Fails with ``moved to `plugins.command.*.shutdown_timeout_secs` ``, from a match arm kept for the old name |
| A stored conversation config                | Moved to the new path, from a list of renamed keys in `jp_conversation::compat`                            |

The list in `jp_conversation::compat` contains two renamed keys, and only
`plugins.shutdown_timeout_secs` has an `assign` match arm.

### What relaxing unknown keys cost without this rule

A configuration written for a newer JP fails to load in an older one, and one
misspelled key blocks every command (T-1j1mmpq).
[PR #1462] changes the default so that an unknown key is ignored and named on
stderr.
That needs an exact list of the unknown keys in every source.
The PR produces the list by making config types lenient in serde, walking files
against the schema, and having each `assign` implementation record the keys it
does not match.

Three review rounds produced 17 findings.
Ten of them have one of three causes, and all three causes come from asking
typed code which keys are unknown:

| Cause                                                         | Findings | Example                                                                                                                                                     |
| ------------------------------------------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Whether a key is unknown depends on the existing value        | 2        | An MCP server stored in a conversation with the stdio transport dropped an assigned `url` as unknown, without a report.                                     |
| Two detectors and two parsers have to agree                   | 5        | A JSON `--cfg` value holding a `{ value, strategy }` wrapper beside `"*"` defaults reported a known key as unknown.                                         |
| An ignored key still takes effect through its enclosing table | 3        | `--cfg assistant.model.parameters.reasoning.exlcude=true` over `reasoning = "off"` switched reasoning to its table form, although its only key was ignored. |

Each finding has a local fix, and each round of fixes was followed by more
findings with the same causes.

Stored conversation configs do not have these problems.
`jp_conversation::compat` walks the stored value against the schema, removes
keys not in the schema, and only then deserializes into typed structs.

### What this decision excludes

- **Unknown-key policy.** Whether JP fails, reports, or ignores an unknown key.
- **Free-form values.** Tool `options`, plugin `options`, and provider
  parameters have no schema to walk or to split an environment key by
  (T-1z6a7kx, T-222tnmg).
- **Whether the value of a short form is kept** when a later layer adds fields
  (T-239zx0a).
- **A way for a config file to clear a value** that an earlier layer set
  (T-247hyq5).

## Decision

### The schema decides which keys are known

1. **Validity depends only on the schema and the key.** Whether a key is known
   never depends on the existing value being updated, such as whether an earlier
   layer used a short form or a table, or which variant a conversation stores.
2. **Unknown keys are removed before typed parsing runs.** Any table left empty
   after unknown keys are removed is pruned as well, so an ignored key has no
   side effect through its enclosing table.
   An explicitly written `{}` table is preserved.
3. **Typed code does not report unknown keys.** Deserializers and `assign`
   implementations receive only keys defined in the schema.
   A known key that `assign` cannot apply is an error: either a bug, or a key
   valid only for a different variant (such as `url` assigned to an MCP server
   using the stdio transport).
4. **An environment key is resolved to path segments by the schema.** This
   happens once, before the key is assigned.

The rules cover every source: config files, files passed to `--cfg`, `--cfg`
assignments and JSON objects, `JP_CFG_*` variables, the configuration block of a
query draft, and stored conversation configs.

Under this decision alone, unknown keys still fail the command.

> [!TIP]
> [RFD 164] defines the unknown-key policy.
> Unknown keys are ignored with a notice by default, and `config.unknown_fields`
> changes the action globally or per path.

### Retired keys

A key that has been moved or removed is **retired**.
Retired keys live in a single registry beside the schema.
Each entry records the old path and its replacement, or migration guidance when
the key was removed.

The schema walk classifies each key as known, retired, or unknown.
Any path defined in the schema is known, even if the retired list also contains
it.
An environment variable name that resolves to a known path takes that path, even
when another segmentation matches a retired key.

| Source                                                                                                                     | Retired key handling                                                                              |
| -------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| User-authored input: a config file, a `--cfg` argument, a `JP_CFG_*` variable, or the configuration block of a query draft | Fails with an error naming the replacement                                                        |
| A stored conversation config                                                                                               | Migrated to its new path, or dropped if no replacement path exists. The conversation still loads. |

This error applies regardless of the unknown-key policy.
JP can skip an unknown key because it may come from a newer version.
For a retired key, JP knows the key is obsolete and that silently skipping it
would change the intended configuration.

### A dotted assignment equals the same table in a file

For every path defined in the schema, every value `v` that path accepts, and
every configuration `base`:

```text
assign(base, "a.b.c", v) == merge(base, { a: { b: { c: v } } })
```

`assign` is a dotted `--cfg` key or its `JP_CFG_*` spelling, and `merge` applies
a config file layer.
As in [RFD 151], equality is between the resolved configs.

An assignment operator also chooses how a list, map, or merged string combines
with `base`, which a file chooses with `{ value, strategy }`.
`=` on a list replaces the list, for example, where a plain list in a file uses
the default strategy of its field.
The law compares each assignment against a file table using the same merge
strategy.

Two categories of exception are allowed, and no others:

1. **File-scoped keys have no assignment form.** For example, `extends` resolves
   paths relative to the file that declares it.
2. **Assignments support operations that config files cannot express.** For
   example, `key:=null` clears a value from an earlier layer, and
   `list.0.field=v` updates a single list element.

Every exception is listed beside the law test under one of these two categories.
Any other difference is a bug, and adding a third category requires amending
this RFD.

> [!TIP]
> [RFD 163] moves file-scoped and run-level keys into a dedicated type and
> specifies where each key can appear.

## Consequences

### What follows

- **One detector.** The schema walk that reads stored configs is the detector
  for every source.
  A file is parsed to a raw value, walked, and then deserialized.
  A dotted key is resolved against the schema and filtered out before `assign`
  runs when it is not in the schema.
- **Config types are strict in serde.** Typed deserializers receive only known
  keys, so an unexpected key signals a mismatch between serde and the schema and
  fails deserialization.
- **`assign` takes no collector for unknown keys.** An arm that matches nothing
  returns an error.
- **One registry of retired keys.** It replaces the match arms kept for old
  names and the list of renamed keys in `jp_conversation::compat`.
  A config file using a retired key fails with an error naming its replacement.
- **An assignment onto a short form switches it to the table.** `--cfg
  conversation.labels.stage.run=allow` over `stage = "review"` gives the
  configuration the file table gives.
  T-239zx0a decides whether the value of the short form is kept; the law
  requires a file and an assignment to agree either way.
- **Hand-written implementations describe every key.** A type with a custom
  `Deserialize` or `Schematic` implementation must declare every key it accepts
  in its schema, because omitted keys are removed before deserialization.
- **The law has a test.** It covers every path defined in the schema, including
  keys inside map entries and both forms of settings that accept a short form or
  a table, written as a file table, a dotted `--cfg` key, and a `JP_CFG_*`
  variable.
- **Any difference outside the two exception categories is a bug.** T-239zx0a
  tracks the known discrepancies for settings that accept either a short form or
  a table.

The three causes in
[Context](#what-relaxing-unknown-keys-cost-without-this-rule) map onto the
rules.
Rule 1 removes the first, one detector with strict types removes the second, and
rule 2 removes the third.

The work is tracked in [T-2cmt3a8], with one child ticket per step.

### What it costs

- **The schema becomes authoritative for input.** A schema that omits a key
  drops valid configuration, where before it only produced wrong documentation.
  The risk moves to whoever writes a `Schematic` implementation by hand.
- **A type error loses its position in a file that has unknown keys.** That file
  is deserialized from the cleaned intermediate value, which has no line or
  column numbers.
  Files without unknown keys are deserialized directly from source text.
- **Ambiguous unions are not cleaned.** The walk selects a union variant by its
  tag or JSON shape and skips the value when multiple variants match.
  Strict deserialization then fails on a misspelled key inside that value
  instead of removing it under rule 2.
  A test enumerates these ambiguous unions from the schema so adding one is
  caught in review.
- **Resolving environment keys by schema is the riskiest change.** It replaces
  the per-arm splitting for every variable at once.
  The guard is
  `every_key_is_assigned_the_same_from_the_environment_and_the_command_line`,
  extended to keys inside map entries.
- **The retired-keys registry only grows.** An entry can only be removed once no
  config files or stored conversations still use the key, which JP cannot
  measure.

## Alternatives

### Each `assign` implementation reports unknown keys

[PR #1462] built this.
`assign` takes a collector, an arm that matches nothing records the key and
returns success, and a value deserialized whole is walked against the schema of
its type.
It makes about 90 implementations a second detector beside the schema walk, and
each one decides what is unknown from the current runtime value.
The ten findings in Context came from this design, and only review finds the
next one.

### A trait per config type that declares its unknown-key behavior

Each config type would implement a trait declaring its known keys and
unknown-key handling.
Each type already declares its keys in its schema, which describes flattened
maps and tagged unions and can carry a marker for anything else a walk needs.
The trait would be a third declaration per type that has to agree with serde and
`assign`.
It also cannot describe the options of a command plugin, because a plugin is a
separate binary.
Reconsider a trait for a type whose known keys depend on something other than
the document.

### Fix each finding as it is reported

Three review rounds each found more.
A fix adds a guard to one `assign` implementation or one branch of the walk, and
the number of places that have to agree stays the same.

### Refuse each moved key where it is read

Each moved key gets a custom error only in whichever loader is updated.
That split caused the `assign` match arm and `jp_conversation::compat` to cover
different sources, and left config files reporting a generic unknown-field error
instead of the new key path.

Treating a moved key as an unknown key is worse once unknown keys can be
skipped.
A file that still uses the old name of a setting then loads without that
setting.

## References

- [RFD 151]: the associativity law for merging, which this decision follows in
  form.
- [PR #1462]: the change whose review findings are counted in Context.
- [T-2cmt3a8]: the tracking ticket, and the four tasks under it.
- T-1j1mmpq: unknown config keys fail the load.
- T-1z6a7kx: `JP_CFG_*` keys inside maps and free-form values.
- T-222tnmg: a schema for plugin options.
- T-239zx0a: keeping the value of a short form when a later layer adds fields.
- T-247hyq5: a config file cannot clear a value an earlier layer set.
- `crates/jp_conversation/src/compat.rs`: the schema walk for stored configs,
  and `RENAMED_KEYS`.
- `crates/jp_config/src/assignment.rs`: `AssignKeyValue`, `missing_key`, and
  `moved_key`.
- `crates/jp_config/src/plugins.rs`: the match arm kept for a moved key.
- `crates/contrib/schematic_macros/src/common/macros.rs`: where
  `#[derive(Config)]` emits `deny_unknown_fields`.
- `crates/jp_config/src/assignment_tests.rs`: the environment and command-line
  comparison test.
- `crates/jp_config/src/delta/law_tests.rs`: the existing law tests.

[PR #1462]: https://github.com/dcdpr/jp/pull/1462
[RFD 151]: 151-config-merging-is-associative.md
[RFD 163]: 163-config-section-for-run-settings.md
[RFD 164]: 164-unknown-configuration-keys.md
[T-2cmt3a8]: ../ticket/2cmt3a8-config-keys-are-decided-by-the-schema.md
