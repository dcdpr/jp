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
configuration source, and removes unknown keys before typed code reads the
value.
For every path the schema names, a dotted assignment (`--cfg a.b.c=v` or
`JP_CFG_A_B_C=v`) resolves to the same configuration as the same table in a
config file.

## Context

### Three mechanisms decide whether a key is known

JP reads configuration from config files, `--cfg` arguments, `JP_CFG_*`
environment variables, the configuration block of a query draft, and the config
stored with a conversation.
Which keys those sources accept is decided in three places:

| Source                                                                            | Decided by                                                                                                                | An unknown key           |
| --------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| A config file, a file passed to `--cfg`, the configuration block of a query draft | serde: every `#[derive(Config)]` type rejects unknown fields unless it is marked `allow_unknown_fields`                   | Fails the whole load     |
| A `--cfg` assignment or JSON object, a `JP_CFG_*` variable                        | The match arms of about 90 `AssignKeyValue::assign` implementations, and serde for a value that a type deserializes whole | Fails with `unknown key` |
| A stored conversation config                                                      | A walk of the raw value against the `AppConfig` schema in `jp_conversation::compat`, before typed parsing                 | Is removed and logged    |

The schema and both parsers are derived from the same Rust types, so the three
usually agree.
Nothing makes them agree, and the `assign` arms differ from the other two in two
ways.

### An assignment depends on the value it lands on

`--cfg conversation.labels.stage.run=allow` fails with `unknown key` when an
earlier layer wrote the label as `stage = "review"` or as a list, because the
arm for a string or list label has no `run`.
The same table in a later config file is accepted:

```toml
[conversation.labels.stage]
run = "allow"
```

`provider` assigned to a model written as an alias, a field assigned to a prompt
section written as a string, and a field assigned to an example written as a
string all fail the same way.
In each case the schema names the key, and whether `assign` accepts it depends
on what an earlier layer happened to write.

### An environment key is split by the code that consumes it

An environment variable separates path segments with `_`, which also occurs
inside names.
Each `assign` arm splits the key as it consumes it, and a map takes its entry
name up to the first `_`.
`JP_CFG_CONVERSATION_TOOLS_FS_READ_FILE_ENABLE=false` therefore reads `fs` as
the tool name and fails on `read_file_enable` (T-1z6a7kx).

The test
`every_key_is_assigned_the_same_from_the_environment_and_the_command_line`
compares the two spellings for every path `AppConfig::fields()` lists.
That list names each map once, so the test never assigns a key inside a map
entry.

### A key that moved is handled per source

`plugins.shutdown_timeout_secs` moved to
`plugins.command.*.shutdown_timeout_secs`.
Each source treats the old key differently:

| Source                                      | The old key                                                                                                |
| ------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| A config file                               | Fails as an unknown field, with no mention of the new path                                                 |
| A `--cfg` assignment or `JP_CFG_*` variable | Fails with ``moved to `plugins.command.*.shutdown_timeout_secs` ``, from a match arm kept for the old name |
| A stored conversation config                | Is moved to the new path, from a list of renamed keys in `jp_conversation::compat`                         |

The list in `jp_conversation::compat` names two renamed keys, and only this one
has a match arm.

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

| Cause                                                             | Findings | Example                                                                                                                                                     |
| ----------------------------------------------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Whether a key is unknown depends on the value it lands on         | 2        | An MCP server stored in a conversation with the stdio transport dropped an assigned `url` as unknown, without a report.                                     |
| Two detectors and two parsers have to agree                       | 5        | A JSON `--cfg` value holding a `{ value, strategy }` wrapper beside `"*"` defaults reported a known key as unknown.                                         |
| An ignored key still has an effect through the table that held it | 3        | `--cfg assistant.model.parameters.reasoning.exlcude=true` over `reasoning = "off"` switched reasoning to its table form, although its only key was ignored. |

Each finding has a local fix, and each round of fixes was followed by more
findings with the same causes.

Stored conversation configs do not have these problems.
`jp_conversation::compat` walks the stored value against the schema, removes
what the schema does not name, and only then runs typed code.

### What this decision excludes

- **What JP does with an unknown key it has found**: fail, report it, or ignore
  it.
- **Free-form values.** Tool `options`, plugin `options`, and provider
  parameters have no schema to walk or to split an environment key by
  (T-1z6a7kx, T-222tnmg).
- **Whether the value of a short form is kept** when a later layer adds fields
  (T-239zx0a).
- **A way for a config file to clear a value** that an earlier layer set
  (T-247hyq5).

## Decision

### The schema decides which keys are known

1. **Known is a function of the schema and the input.** Whether a key is known
   never depends on the value the key is assigned into: a short form or a table,
   or which variant of a setting a conversation stores.
2. **Unknown keys are removed before typed code runs.** A table left empty by
   the removal is removed with them, so an ignored key has no effect through the
   table it was written in.
   A table written as `{}` stays.
3. **Typed code does not report unknown keys.** Deserializers and `assign`
   implementations receive only keys the schema names.
   A known key that `assign` cannot place is an error.
   It is either a bug, or a key that belongs to another form of the value, such
   as `url` assigned to an MCP server that uses the stdio transport.
4. **An environment key is resolved to path segments by the schema.** This
   happens once, before the key is assigned.

The rules cover every source: config files, files passed to `--cfg`, `--cfg`
assignments and JSON objects, `JP_CFG_*` variables, the configuration block of a
query draft, and stored conversation configs.

Under these rules alone, an unknown key fails the command, as it does without
them.

> [!TIP]
> [RFD 164] decides what JP does with an unknown key.
> It is ignored with a notice by default, and `config.unknown_fields` changes
> the action for every key or per path.

### Retired keys

A key that JP accepted before, and that has since moved or been removed, is
**retired**.
Retired keys are kept in one list beside the schema.
Each entry names the old path and what replaces it: the path the key moved to,
or what to do now that the key is gone.

The walk gives one of three answers for a key: known, retired, or unknown.
A path the schema names is known, whatever the list says.
An environment variable name that reads as a known path is that path, even when
another reading of the name is retired.

| Where the key is                                                                                                           | A retired key                                                                                                  |
| -------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| Anything a user writes: a config file, a `--cfg` argument, a `JP_CFG_*` variable, the configuration block of a query draft | Is an error that names the replacement                                                                         |
| A stored conversation config                                                                                               | Is moved to its new path, or dropped when the stored config has no place for it. The conversation still loads. |

The error does not depend on what JP does with unknown keys.
JP can be lenient about an unknown key because it cannot know what the key
means.
It knows what a retired key meant, and that skipping the key changes the
configuration.

### A dotted assignment equals the same table in a file

For every path the schema names, every value `v` that path accepts, and every
configuration `base`:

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
The law compares an assignment with the file that states the strategy the
assignment applies.

Two kinds of difference are allowed, and no others:

1. **A key that describes the config file declaring it has no assignment form.**
   `extends` names files relative to the file that declares it.
2. **An assignment can state an operation that a file cannot.** `key:=null`
   clears a value that an earlier layer set, and `list.0.field=v` edits one
   element of a list.

Each instance is listed beside the test of this law, under its kind.
Any other difference is a bug, and allowing a third kind means amending this
RFD.

> [!TIP]
> [RFD 163] gives the keys of the first kind a type of their own, and says for
> each where it can be written.

## Consequences

### What follows

- **One detector.** The schema walk that reads stored configs is the detector
  for every source.
  A file is parsed to a raw value, walked, and then deserialized.
  A dotted key is resolved against the schema, and dropped before `assign` when
  the schema does not name it.
- **Config types are strict in serde.** Typed code sees only known keys, so a
  deserializer that meets a key it does not accept has found a parser that
  disagrees with the schema, and fails.
- **`assign` takes no collector for unknown keys.** An arm that matches nothing
  returns an error.
- **One list of retired keys.** It replaces the match arms kept for old names
  and the list of renamed keys in `jp_conversation::compat`.
  A config file that uses an old key is told where the key went.
- **An assignment onto a short form switches it to the table.** `--cfg
  conversation.labels.stage.run=allow` over `stage = "review"` gives the
  configuration the file table gives.
  T-239zx0a decides whether the value of the short form is kept; the law
  requires a file and an assignment to agree either way.
- **Hand-written implementations describe every key.** A type with its own
  `Deserialize` or `Schematic` implementation names every key it accepts in its
  schema, because a key the schema omits is removed before the parser sees it.
- **The law has a test.** It covers every path the schema names, including a key
  inside a map entry and both forms of a setting that takes a short form or a
  table, written as a file table, a dotted `--cfg` key, and a `JP_CFG_*`
  variable.
- **A difference outside the two kinds is a bug.** T-239zx0a lists the ones
  known for settings that take a short form or a table.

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
  is deserialized from the cleaned value, which has no lines or columns.
  A file without unknown keys is deserialized from its text.
- **A union the walk cannot tell apart is not cleaned.** The walk picks a union
  variant by its tag or by the JSON shape of the value, and leaves the value
  alone when two variants could hold it.
  Strict types then fail on a misspelled key inside such a value, where rule 2
  would have removed it.
  A test lists these unions from the schema, so that adding one is a visible
  change.
- **Resolving environment keys by schema is the riskiest change.** It replaces
  the per-arm splitting for every variable at once.
  The guard is
  `every_key_is_assigned_the_same_from_the_environment_and_the_command_line`,
  extended to keys inside map entries.
- **The list of retired keys only grows.** An entry can go once no config file
  or stored conversation is expected to hold the key, and nothing measures that.

## Alternatives

### Each `assign` implementation reports unknown keys

[PR #1462] built this.
`assign` takes a collector, an arm that matches nothing records the key and
returns success, and a value deserialized whole is walked against the schema of
its type.
It makes about 90 implementations a second detector beside the schema walk, and
each one decides what is unknown from the value in front of it.
The ten findings in Context came from this design, and only review finds the
next one.

### A trait per config type that declares its unknown-key behaviour

Each config type would implement a trait that says which keys it knows and what
happens to the rest.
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

A key that moves gets an error in whichever loader someone remembers to change.
That is how the match arm and the list in `jp_conversation::compat` came to
cover different sources, and why a config file that uses an old key is not told
where the key went.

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
