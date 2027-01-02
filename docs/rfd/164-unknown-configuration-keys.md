# RFD 164: Unknown Configuration Keys

- **Status**: Accepted
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-23
- **Requires**: [RFD 162]
- **Extends**: [RFD 163]
- **Summary**: Ignores unknown config keys with a notice by default, and adds
  `config.unknown_fields` to reject or silence them per path.

## Summary

An unknown configuration key is ignored and named once on stderr with its
source.
A configuration written for a newer JP then loads in an older one, and a
misspelled key does not block every command.
The `config.unknown_fields` run setting changes the action to `error` or
`ignore`, for every key or per path, and unknown keys in plugin and MCP server
settings are rejected unless an override relaxes them.

## Motivation

```sh
jp query --cfg editor.cdm=vim "..."
```

This fails with `editor.cdm: unknown key`.
A config file behaves the same way: one key that the running version of JP does
not recognize, in any config file, fails the load and every command with it.
A workspace config is committed and shared by people on different versions of
JP, so a key added for a newer version stops `jp` for everyone who has not
upgraded.

The opposite default has the opposite cost, because `max_retires = 3` would then
load without any message.
Neither default suits every workspace, so the action is a setting (T-1j1mmpq).

Some keys cannot take a lenient default.
A misspelled `run = "deny"` on a command plugin, or a misspelled `checksum` on
an MCP server, leaves a binary running under a weaker policy than the file meant
to set.

The label vocabulary that `jp ticket` and `jp wiki` read from their options
rejects unknown fields as well, so a new vocabulary field breaks every plugin
binary built before it.

[PR #1462] built most of the behavior described here, with each `assign`
implementation reporting the keys it does not recognize.
Its review led to [RFD 162], and this RFD describes that behavior on top of that
decision.

Five findings were open when that review stopped.
One is about where the setting is stored, and [RFD 163] covers it.
The other four are unknown-key cases that the implementation got wrong:

- `url` assigned to an MCP server that a conversation stores with the stdio
  transport was dropped without a report.
- `{"exlcude": true}` assigned over `reasoning = "off"` switched reasoning to
  its table form.
- `"*"` beside a `{ value, strategy }` wrapper in a JSON `--cfg` value was
  reported as unknown.
- A misspelled key on a URL attachment without `//` failed with an unrelated
  error.

## Design

### The default

```text
Ignoring unknown configuration field `editor.cdm` in a `--cfg` argument.
```

JP skips the key, applies the rest of the configuration, and runs the command.
The notice names where the key was written:

| Source                                         | Named as                          |
| ---------------------------------------------- | --------------------------------- |
| A config file, including one passed to `--cfg` | The path of the file              |
| A `--cfg` assignment or JSON object            | ``a `--cfg` argument``            |
| A `JP_CFG_*` variable                          | The name of the variable          |
| The configuration block of a query draft       | `the query's configuration block` |

A notice is printed once per process.

### The setting

```toml
[config.unknown_fields]
default = "notify"   # "error" | "notify" | "ignore"

[config.unknown_fields.overrides]
"conversation.tools.*.sandbox" = "ignore"
```

| Action   | On stderr                           | Command outcome      |
| -------- | ----------------------------------- | -------------------- |
| `error`  | Every rejected key, with its source | Fails before it runs |
| `notify` | One line per key                    | Runs                 |
| `ignore` | Nothing                             | Runs                 |

The default is `notify`.
JP logs every unknown key at `warn`, regardless of the configured action.

The setting governs unknown keys only.
A retired key ([RFD 162]) always fails, regardless of `config.unknown_fields`.

Setting `default = "error"` causes a configuration using a field from a newer
version of JP to fail in older versions unless an override relaxes that path.
The setting's documentation notes this trade-off.

### A run setting read after the last source

`config.unknown_fields` is a run setting ([RFD 163]).
It applies to one run, and no conversation stores it.
It describes the run and not a file, so it can be written in a config file, a
`JP_CFG_*` variable, or a `--cfg` assignment:

```sh
# Relax one run in a workspace that sets `default = "error"`.
jp query --cfg config.unknown_fields.default=notify "..."

# Check the configuration strictly in CI.
JP_CFG_CONFIG_UNKNOWN_FIELDS_DEFAULT=error jp query "..."
```

Run settings accumulate in load order ([RFD 163]): the implicitly loaded files,
then `JP_CFG_*` variables, then the `--cfg` arguments from left to right, files
and assignments alike.
`--cfg NONE` discards what accumulated before it.

JP reads this setting once, after the last source.
The value it has then governs every unknown key of the run, including a key in a
source that was read before the setting was written, and a key in the
configuration block of a query draft.
As a result, a `--cfg` argument can relax a strict workspace file, and a CI
environment variable can enforce `error` across every config file.

### Overrides

An override maps a dot-delimited path to an action.
`*` matches one segment, such as a tool name.
An entry covers the key it names and every key below it.

When several entries cover a key, the most specific one wins:

1. The longest path.
2. Then the path with the fewest `*` segments.
3. Then an entry from the configuration over a built-in one.
4. Then the entry set last, counted across config layers.

Overrides reach every field of the configuration.
A shared file can use `conversation.tools.<name>.sandbox` from a newer JP and
stay loadable in older ones with the override above, while `default` stays
`error`.

Three details ensure a single override suffices for a key:

- **Quoting.** `"providers.llm" = "ignore"` and the unquoted `providers.llm =
  "ignore"`, which TOML parses as nested tables, mean the same.
- **Wrappers.** A key inside a `{ value, strategy }` wrapper is reported without
  the `value` segment, so an override covers a map or list written either way.
- **Typos.** An `error` entry whose path names no known field prints `Unknown
  override: config.unknown_fields.overrides."conversation.tols"`.
  `notify` and `ignore` entries are not checked, because they are meant to match
  keys this version of JP does not know.

### Keys rejected by default

| Path                                               | Risk of a misspelled key                                              |
| -------------------------------------------------- | --------------------------------------------------------------------- |
| `plugins.command.<name>` and `plugins.command.'*'` | Leaves a plugin under a weaker `run` policy, or its binary unverified |
| `providers.mcp.<name>`                             | Leaves a server binary unverified                                     |

These are built-in `error` entries at the paths an override would use, and they
rank by the rules above.
An override at least as specific relaxes one: `"plugins.command.*" = "notify"`
for every plugin, or `"providers.mcp.*.cheksum" = "ignore"` for one key.
`default` does not relax them, and neither does an override on a shorter prefix
such as `plugins`.

Every other key takes `default`, tool settings and access rules included.

The built-in entries come from a marker in the schema on the types at those
paths.
The marker is data for this check and has nothing to do with parsing.
Every config type is strict in serde ([RFD 162]), and the marker only says which
action an unknown key takes by default at that path.

### Environment variables

An unknown key from a variable is reported as a dotted path with the name of the
variable: `assistant.nmae` in `JP_CFG_ASSISTANT_NMAE`.

JP resolves a variable name to path segments by the schema ([RFD 162]), which
settles two cases:

- **A key inside a typed map.** `JP_CFG_CONVERSATION_TOOLS_FS_READ_FILE_ENABLE`
  is the tool `fs_read_file` and the field `enable`.
  When a name can be read as an entry name and a known field in two ways, JP
  fails and names both readings.
- **An unknown tail.** The part of a name that matches nothing cannot be split,
  so it is reported as one segment: `JP_CFG_STYLE_GONE_DEEPER` is
  `style.gone_deeper`.
  An override matches the tail under any split at `_`, so overrides for
  `style.gone_deeper`, `style.gone.deeper`, and `style.gone` all cover it.

An override path cannot be spelled in a variable name for the same reason.
`JP_CFG_CONFIG_UNKNOWN_FIELDS_OVERRIDES_PROVIDERS_LLM=ignore` is an error that
points at the JSON form:

```sh
JP_CFG_CONFIG_UNKNOWN_FIELDS_OVERRIDES=:'{"providers.llm":"ignore"}'
```

Keys inside free-form values (tool and plugin `options`, provider parameters)
have no schema to be split by and stay as they are (T-1z6a7kx).

### Commands, the editor, and plugin hosts

| Place                                    | Behavior                                                                                                                                                                                                             |
| ---------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `jp config set`                          | Rejects unknown keys regardless of `config.unknown_fields`, so it never reports success for a key it did not write.                                                                                                  |
| The configuration block of a query draft | Checked like a config file. A rejected key reopens the editor with the reason, and a notified key is named after the editor closes. A saved draft that holds an unknown key is shown as written when it is reopened. |
| A plugin host                            | A notified key is printed once per process, however often the host reloads its configuration. A rejected key fails that reload, and the host keeps the configuration it had.                                         |
| A query started by a plugin              | Checked under the setting from the config files, the environment, and the `cfg` list of the request.                                                                                                                 |

### Stored data

The setting does not govern stored data.
Unknown keys in a stored conversation config are removed and logged when the
config is read, because a conversation written by a newer JP has to load.
A stored compaction event with an unknown policy option is rejected.

### Half of a required pair

A dotted assignment onto a short form switches it to the table ([RFD 162]), so
one half of a pair can arrive alone, as in `--cfg
assistant.model.id.provider=openai` over a model written as an alias.
The configuration then fails when it is built, and the error names both fields:

```text
assistant.model.id.provider: cannot set `provider` without `name`, use `{ provider, name }`
```

### One clean step for every source

Every source goes through the same step before typed code reads it:

```text
config file, --cfg file, draft block ---- parse -----------+
--cfg assignment, --cfg JSON, JP_CFG_* -- resolve the key -+
                                                           |
                                                           v
                                          walk against the schema
                                               |             |
                                               v             v
                               unknown paths, with source   cleaned value
                                               |             |
                                               v             v
                   checked against `config.unknown_fields`   typed code
```

The step returns the cleaned value and the unknown paths with their source.
A `--cfg` or `JP_CFG_*` key is resolved against the schema first, and skipped
before `assign` when it is not in the schema.

JP checks the collected paths against the setting once, after every source is
read and before the command runs.
The configuration block of a query draft and the `cfg` list of a plugin request
are checked when they arrive.

Applying a `--cfg` argument does not report unknown keys.
Because key validity does not depend on the target configuration ([RFD 162]),
each argument is cleaned once when the pipeline resolves it.
The pipeline then applies `--cfg` as [RFD 079] describes, without re-checking
for unknown keys.

The setting is a run setting with a type of its own ([RFD 163]), so resolving it
needs no application config.

Four inputs show what the step does:

| Input                                                                | Result                                                                                                                                         |
| -------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `url` assigned to an MCP server that uses the stdio transport        | `url` is a known key, so the assignment fails and names the mismatch.                                                                          |
| `{"exlcude": true}` assigned over `reasoning = "off"`                | The object is cleaned to nothing and the assignment is dropped, so reasoning stays `off`. The same table in a file goes through the same step. |
| `"*"` beside a `{ value, strategy }` wrapper in a JSON `--cfg` value | `"*"` is a known key and is applied. The test of the law in [RFD 162] covers the path.                                                     |
| A misspelled key assigned to an attachment written as a URL          | The key is dropped before `assign` reads the URL, and reported like any other unknown key.                                                     |

### Plugin options

Plugin `options` and tool `options` are free-form, and the walk does not enter
them.
The setting does not reach them either.
A plugin receives no run setting ([RFD 163]), and applying the setting to plugin
options is the work of the host once a plugin declares a schema for them
(T-222tnmg).

Until then, a plugin skips a field it does not recognize in its own options and
logs it.
For the label vocabulary of `jp ticket` and `jp wiki`, this replaces failing on
the field.
`jp ticket check` and `jp wiki check` report unrecognized vocabulary fields as
problems, so CI stays strict.
A plugin tool call skips and logs unrecognized option fields like any other
plugin command, without surfacing them to the assistant.

## Drawbacks

- **A misspelled key can weaken a rule.** Tool settings, access rules, and
  compaction policy tables take `default`, so a typo in one of them is skipped
  with a notice instead of failing the load.
  A workspace that wants those strict sets `default = "error"` or an override
  such as `"conversation.tools" = "error"`.
- **A notice repeats on every run.** A shared file that uses a newer key prints
  one line per run in an older JP until someone adds an `ignore` override.
- **`error` trades away compatibility.** A strict workspace has to list each
  newer field it uses as an override.
- **Precedence has four steps.** Most configurations need none of them, and a
  user who writes two overlapping overrides has to know the order.
- **An override matches an environment tail loosely.** `style.gone` covers
  `JP_CFG_STYLE_GONE_DEEPER` whether the key was meant as `gone.deeper` or
  `gone_deeper`.
- **The setting stops at plugin options.** With `default = "error"`, a
  misspelled field in the options of a plugin does not fail `jp ticket create`.
  `jp ticket check` reports it, and T-222tnmg closes the gap.

## Alternatives

### Keep failing by default

`error` as the default catches every typo.
It keeps the failure this RFD starts from: a shared configuration breaks every
older JP.
A workspace that prefers it sets one key.

### Two levels and an allow list

T-1j1mmpq first proposed `unknown_fields = "warn" | "error"` with a list of
allowed paths.
An allowed path then has to mean either "report it" or "say nothing", and a
lenient workspace cannot make one section strict.
Three actions with per-path overrides cover both.

### Reject in the parser where a typo is dangerous

Plugin settings, MCP settings, and policy tables could stay strict in a way no
setting relaxes.
An older JP could then never load a file that uses a newer key in one of those
sections.
A built-in `error` entry gives the same default and leaves the user a way out.

### Reject by default in more sections

Tool access rules and compaction policy tables could get built-in `error`
entries too.
A strict default there would again stop an older JP on a shared file that uses a
newer tool setting, until someone adds an override.
This RFD limits the built-in entries to the settings that decide whether a
binary runs.
The marker makes adding a type a one-line change if that proves too narrow.

### Apply the setting from where it is written

The setting would govern only the sources read after it, as `config.load_paths`
governs only the lookups after it ([RFD 163]).
A workspace file is read before every `JP_CFG_*` variable and every `--cfg`
argument.
Neither the one-run override nor the variable set in CI could then reach a key
in that file, and those two uses are why the setting can be assigned at all.

### Plugins apply the setting to their own options

The host would send `config.unknown_fields` to each plugin in `init`, and `jp
ticket` and `jp wiki` would apply it to their label vocabulary.
[PR #1462] built this.
It puts a second copy of the precedence rules in separate binaries, it sends a
run setting out of the host, and a plugin cannot name the file a field came
from.
The field in `init` would also outlive its purpose once the host checks plugin
options (T-222tnmg).

## Non-Goals

- **Applying the setting to plugin options.** The host does that once a plugin
  declares a schema for its options (T-222tnmg).
- **Whether the `--cfg` arguments of a plugin host apply to the queries it
  starts** (T-24a2j5s).
- **Keeping the value of a short form** when a later layer adds fields
  (T-239zx0a).
- **Environment keys inside free-form values** (T-1z6a7kx).
- **A `jp config schema` command** (T-239zx0b).
- **Reporting a failed plugin tool call** as a failure and not a lost call
  (T-229vp8c).
- **Named config blocks** (T-234j409).

## Risks and Open Questions

### Ambiguous unions

A misspelled key inside an ambiguous union skipped by the walk is a hard error
regardless of `config.unknown_fields` ([RFD 162]).
How many such unions the configuration has is not counted yet.
The test that RFD 162 adds lists them.

### A file-level type error loses its position

A file that has unknown keys is deserialized from the cleaned value, so a type
error in the same file is reported without a line and column ([RFD 162]).

### Queries started by a plugin host

A host started with `--cfg config.unknown_fields.default=error` does not apply
that to the queries it starts, because no `--cfg` argument of the host applies
to them.
T-24a2j5s decides the rule for every setting.

## Implementation Plan

The plan builds on the work of [RFD 162] and on phases 3 and 5 of [RFD 163].

### Phase 1: The setting and the check

Add `config.unknown_fields` as a run setting that `--cfg` and `JP_CFG_*` can
set, with `default`, `overrides`, the precedence rules, the schema marker, and
the built-in entries.
Check the unknown paths of files, `--cfg` arguments, and `JP_CFG_*` variables
once per run, and print notices once per process.
Keep `jp config set` strict.
This phase changes the default from failing to `notify`, and ships with the
built-in `error` entries so that plugin and MCP settings are never lenient.

### Phase 2: Environment keys

Report the unknown tail of a variable name as one segment, match overrides
against it under any split, and refuse an override path in a variable name with
the pointer to the JSON form.
Depends on phase 1.

### Phase 3: The query draft

Check the configuration block of a query draft, reopen the editor for a rejected
key, and keep a saved draft as written.
Depends on phase 1.

### Phase 4: Plugin hosts

Keep the previous configuration when a reload has a rejected key, and check the
`cfg` list of a plugin request.
Depends on phase 1.

### Phase 5: The label vocabulary

Make the label vocabulary skip and log a field it does not recognize, and report
it in `jp ticket check` and `jp wiki check`.
Can be merged on its own.

### Phase 6: Documentation

Document the setting in `docs/configuration.md`, including what `error` costs.

## References

- [RFD 079]: config sources and load order.
- [RFD 162]: the schema decides which config keys are known.
- [RFD 163]: the `config` section for run settings.
- [PR #1462]: an earlier implementation, most of whose user-facing behavior this
  RFD keeps.
- T-1j1mmpq: the ticket this RFD answers.
- T-1z6a7kx: `JP_CFG_*` keys inside maps and free-form values.
- T-222tnmg: a schema for plugin options.
- T-229vp8c: a failed plugin tool call is reported as a lost call.
- T-234j409: named config blocks.
- T-239zx0a: keeping the value of a short form.
- T-239zx0b: a `jp config schema` command.
- T-24a2j5s: whether the `--cfg` of a plugin host applies to its queries.
- `crates/jp_conversation/src/compat.rs`: the schema walk for stored configs.
- `crates/jp_cli/src/config_pipeline.rs`: `ConfigPipeline`.
- `crates/jp_cli/src/editor.rs`: the configuration block of a query draft.
- `crates/jp_cli/src/cmd/plugin/dispatch.rs`: configuration for plugin requests.
- `crates/jp_label/src/vocabulary.rs`: the label vocabulary.
- On the branch of [PR #1462]: `crates/jp_config/src/unknown.rs` (the check and
  the built-in paths), `crates/jp_config/src/meta.rs` (the setting),
  `crates/jp_config/src/strip.rs` (the walk), and
  `crates/jp_cli/src/unknown_fields.rs` (notices).

[PR #1462]: https://github.com/dcdpr/jp/pull/1462
[RFD 079]: 079-config-sources-and-load-order.md
[RFD 162]: 162-config-keys-are-decided-by-the-schema.md
[RFD 163]: 163-config-section-for-run-settings.md
