# RFD 163: Config Section for Run Settings

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-05-09
- **Requires**: [RFD 079], [RFD 162]
- **Extends**: [RFD 038]
- **Extended by**: [RFD 164]
- **Summary**: Gathers `extends`, `inherit`, and `config_load_paths` under a
  `config` section that conversations never store, and removes `loader.reset`.

## Summary

Settings that describe how one run of JP reads its configuration move into one
`config` section: `extends` becomes `config.extends`, `inherit` becomes
`config.inherit`, and `config_load_paths` becomes `config.load_paths`.
These run settings are a type of their own, separate from the configuration a
conversation stores, so no conversation can hold them.
A `--cfg` file or assignment can add search directories for the names after it,
and a config file can no longer reset the configuration loaded before it ([RFD
038]).

## Motivation

### Conversations store settings that describe a file

Every `base_config.json` holds `extends`, `inherit`, and `config_load_paths`.
The stored base config is the whole resolved `AppConfig`, and those three are
fields of it.
`--cfg WORKSPACE` on an existing conversation writes whichever of the three the
config files set into the event stream, and a turn whose `--cfg` arguments
change `config_load_paths` records it in a config delta.

None of the three means anything in a conversation.
`extends` names paths relative to the file that declared it, and those files are
already merged by the time a config exists.
`inherit` has already stopped the files after the one that declared it.
`config_load_paths` is read once per run from the config files and the
environment ([RFD 079]), never from a conversation.

`jp_config` guards against this in one place.
`LOAD_TIME_ONLY` lists `extends`, `inherit`, and `loader`, and
`PartialConfigDelta::delta` clears those fields so that a computed delta does
not carry them.
The base config and the `WORKSPACE` reset are written without going through that
function.

[PR #1462] shows what this guarding costs when the list grows.
It adds a fourth setting of the same kind (what to do with unknown config keys,
T-1j1mmpq) as a `[config]` section of `AppConfig`.
It keeps the section out of conversations by adding it to `LOAD_TIME_ONLY` and
by refusing it in each command that writes to a conversation.
Review found four paths the guards did not cover:

| Path                               | What happened                                                                              |
| ---------------------------------- | ------------------------------------------------------------------------------------------ |
| `jp config set --id`               | Recorded `[config]` in the conversation and reported success, and the value never applied. |
| A plugin continuing a conversation | Checked its request against the `[config]` stored in the conversation.                     |
| `--cfg WORKSPACE`                  | Wrote `[config]`, `extends`, and `inherit` into the event stream.                          |
| Saving a conversation              | Wrote `[config]` to `base_config.json`.                                                    |

Every path that writes or reads conversation config needs its own guard for as
long as these settings are fields of the type a conversation stores.

### Each setting follows its own rules

| Setting             | Where         | From `--cfg` and `JP_CFG_*` | In a conversation                       |
| ------------------- | ------------- | --------------------------- | --------------------------------------- |
| `extends`           | Document root | Refused as an unknown key   | Base config, `WORKSPACE` resets         |
| `inherit`           | Document root | Accepted, without effect    | Base config, `WORKSPACE` resets         |
| `config_load_paths` | Document root | Accepted                    | Base config, `WORKSPACE` resets, deltas |
| `loader.reset`      | `[loader]`    | Refused as an unknown key   | Never                                   |

`config_load_paths` is accepted from both sources, and only one of them has an
effect.
From the environment it is part of the config that names are looked up in.
From `--cfg` it cannot affect name lookups in the same run ([RFD 079]), whether
it is assigned or set in a file passed to `--cfg`:

```sh
jp q -c team-paths -c dev
```

`team-paths.toml` adds the directory that holds `dev.toml`, and the command
fails with `Config file not found: dev`.
The plugin `list_configs` request lists names from the resolved config of the
host, `--cfg` included, so it lists names that a lookup does not find.

`inherit` in a file passed to `--cfg` has no effect either, and nothing says so.

### `loader.reset` resets more than its file says

[RFD 038] lets a file loaded with `--cfg` declare `[loader] reset = "none"`,
which discards the configuration accumulated before that file.
The reset is declared in a file and takes effect on the command line, where
nothing shows it:

- **It discards matches from other roots.** `-c dev` merges `dev.toml` from
  every config root in order ([RFD 035]).
  A reset in the workspace `dev.toml` discards the `dev.toml` from the
  user-global root without a message.
- **A glob or brace pattern resets in file order.** With `--cfg
  'entries/{a,b}.toml'`, a reset in `b.toml` discards `a.toml`.
- **It rewrites a conversation.** Continuing a conversation with a file that
  resets records a `Reset` event, which drops the values the conversation stored
  for good.
  The user typed a file name.
- **It is silent where it does not apply.** A `[loader]` section in
  `.jp/config.toml` or a `.jp.toml` file does nothing and says nothing.
- **It discards run settings.** A file-declared reset is `NONE` at the position
  of the file, so everything resolved before it goes, including a setting that
  says how the run treats the rest of its configuration (T-1j1mmpq proposes
  one).
  A file named on the command line would replace the policy of the workspace
  without the command line saying so.

## Design

### The `config` section

```toml
[config]
inherit = true
load_paths = [".jp/config", ".jp/config/entries"]
extends = [
    "config.d/**/*",
    { path = "./foo/baz.toml", strategy = "after" },
]
```

| Root-level field    | Run setting         |
| ------------------- | ------------------- |
| `extends`           | `config.extends`    |
| `inherit`           | `config.inherit`    |
| `config_load_paths` | `config.load_paths` |

A **run setting** describes how one run of JP reads its configuration.
[RFD 079] describes what each of the three does.

### Run settings are never stored in a conversation

No run setting is written to a conversation: not to its base config, not to a
config delta, and not by a `WORKSPACE` reset.
`jp config set --id` and the configuration block of a query draft refuse one:

```text
"config.extends" is a run setting and cannot be stored in a conversation
```

A config file loaded with `--cfg` while continuing a conversation gives its
application config to the conversation and its run settings to the run.

This holds whether or not [RFD 141] is accepted.
Under RFD 141 an existing conversation takes no values from config files, and
run settings are then the only part of those files that every run of the
conversation still reads.

### Where a run setting can be written

What a run setting describes decides where it can be written:

| Run setting         | Describes                                                                                                        | Can be written in                                               |
| ------------------- | ---------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `config.extends`    | The file that declares it, and which files merge before or after it                                              | Any config file                                                 |
| `config.inherit`    | The place of the declaring file among the implicitly loaded files, where `false` stops implicit loading after it | An implicitly loaded file, or a file that one of them extends   |
| `config.load_paths` | The run, and which directories `--cfg <name>` searches                                                           | Any config file, a `JP_CFG_*` variable, or a `--cfg` assignment |

`jp config set` writes a run setting when its target is a config file.

A run setting written where it does not apply is never dropped without a
message:

| Written as                                                                                                    | Result                                                                     |
| ------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| `config.extends` or `config.inherit` in a `--cfg` assignment, a `--cfg` JSON object, or a `JP_CFG_*` variable | The command fails with `config.inherit: can only be set in a config file`. |
| `config.inherit` in a file passed to `--cfg`, or in a file that one extends                                   | The file loads, and JP names the setting and the file once on stderr.      |

```text
Ignoring `config.inherit` in .jp/config/dev.toml, because the file was loaded with `--cfg`.
```

An assignment fails because the person who typed it is running the command and
can fix it there.
A file still loads because it is written once and read by others, and the person
running the command is often not the one who can edit it.

`config.extends` and `config.inherit` describe the file that declares them,
which is the first kind of difference [RFD 162] allows between an assignment and
a file.

`config.inherit = false` stops every implicitly loaded file after the one that
declares it.
In the user-global file, that includes the workspace config.
The order is intended: a file that sets it says "this file is mine, and nothing
after it overrides it".

> [!TIP]
> [RFD 164] adds `config.unknown_fields`, which also describes the run and can
> be written wherever `config.load_paths` can.

### `config.load_paths` applies from where it is set

Run settings accumulate in load order: the implicitly loaded files, then
`JP_CFG_*` variables, then the `--cfg` list from left to right.
JP reads a run setting when it needs it.
It needs `config.load_paths` at each `--cfg <name>` lookup, so a lookup searches
the directories set before it:

```sh
# `team-paths.toml` adds `.jp/team`, and `dev` is then searched there as well.
jp q --cfg ./team-paths.toml --cfg dev
jp q --cfg 'config.load_paths+=.jp/team' --cfg dev

# `dev` is looked up before the directory is added.
jp q --cfg dev --cfg ./team-paths.toml
```

The last command fails with `Config file not found: dev`.
The wrong order is an error and never a silent difference.

| Case                                                                                                          | Directories                                                                                   |
| ------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| One `--cfg` argument that resolves to several files (a name found in several config roots, a glob, or braces) | The files are found together, and the directories they add apply to the arguments after them. |
| `--cfg WORKSPACE`                                                                                             | Back to what the implicitly loaded files and `JP_CFG_*` variables set.                        |
| `--cfg NONE`                                                                                                  | Empty, as the next section describes.                                                         |
| The plugin `list_configs` request                                                                             | The names that the first name in the `cfg` list of a plugin request would find.               |

### `NONE` is a clean slate

`--cfg NONE` reads no implicitly loaded config file and no `JP_CFG_*` variable,
so no run setting from them applies either, `config.load_paths` included.
`--cfg NONE --cfg dev` therefore has no directories to find `dev` in.
To run with the configuration of one file alone, name the file by its path:

```sh
jp q --cfg NONE --cfg ./minimal.toml
```

The `config.extends` of that file is still followed, because it belongs to the
file.
A file or assignment after `NONE` sets `config.load_paths` for the names after
it, as anywhere in the `--cfg` list:

```sh
jp q --cfg NONE --cfg ./paths.toml --cfg dev
```

### A config file cannot reset

A config file cannot reset the configuration loaded before it.
There is no `[loader]` section, and `loader.reset` is a retired key ([RFD 162]).
A config file that still declares it fails to load:

```text
`loader.reset` was removed, load the file with `--cfg NONE --cfg <path>`
```

`NONE` and `WORKSPACE` are the two resets, and both are written on the command
line.
A file that needs a clean baseline is loaded with `--cfg NONE --cfg <path>`.
A `Reset` event that a conversation already recorded still replays.

### Run settings are their own type

`AppConfig` has no `config`, `extends`, `inherit`, `config_load_paths`, or
`loader` field.
Run settings are a separate type in `jp_config`:

```rust
/// How one run of JP reads its configuration.
///
/// Not part of `AppConfig`, so code that stores or replays the config of a
/// conversation cannot hold it.
pub struct RunConfig {
    /// Files merged before or after the file that declares them.
    /// The list of each file applies to that file alone.
    pub extends: Vec<ExtendingRelativePath>,

    /// `false` stops implicit loading after the file that declares it.
    pub inherit: bool,

    /// Directories searched for `--cfg <name>`.
    /// Accumulated in load order, and read at each name lookup.
    pub load_paths: Vec<RelativePathBuf>,
}
```

A config file is a document with two parts: the `config` table, and every other
key.
`jp_config::util` splits the raw document into the two when it reads the file,
once, and parses each part as its own type.
A `--cfg` assignment or a `JP_CFG_*` variable goes to one part or the other by
whether its key starts with `config`.

| Type        | Held by                                                                                                                                                         |
| ----------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `RunConfig` | The file loader, and `ConfigPipeline` for name lookup and `list_configs`                                                                                        |
| `AppConfig` | The base config and config deltas of a conversation, `WORKSPACE` resets, the configuration block of a query draft, plugin `query` requests, and `Ctx::config()` |

A conversation layer cannot carry a run setting, in memory or on disk, because
its type has no field for one.
`LOAD_TIME_ONLY`, the clearing in `PartialConfigDelta::delta`, and the removal
of `[loader]` in the pipeline have nothing left to guard and are deleted.

Three outputs describe a config file and are built from the whole document, run
settings included: the exported JSON Schema, the `config.toml` that `jp init`
writes, and `jp config show`.
The config a plugin receives in `init` is the application config and has no run
settings.

### Migration

The root-level `extends`, `inherit`, and `config_load_paths` are retired keys
([RFD 162]), as `loader.reset` is.
A config file, `--cfg` argument, or `JP_CFG_*` variable that uses one fails, and
the error names the replacement:

```text
`extends` moved to `config.extends`
```

A retired key is never skipped.
A file whose `extends` is skipped loads a configuration without the files it
meant to include, and a file whose reset is skipped loads on top of the
configuration it meant to discard.

`JP_CFG_CONFIG_LOAD_PATHS` spells both the retired `config_load_paths` and
`config.load_paths`.
It is read as `config.load_paths` ([RFD 162]), so the variable keeps working.

A stored conversation config needs no migration.
The three root-level fields are dropped when it is read, because a conversation
stores no run settings.
[RFD 144] leaves stored config to those rules.

### Named config blocks

T-234j409 proposes `config.blocks.<name>`: named configurations inside one file,
each loadable with `--cfg` as if it were a file.
A block definition is a run setting by the rule above, since only the values a
`--cfg` selection applies reach a conversation.
`config.blocks` is reserved for that design and not defined here.

## Drawbacks

- **Config files need editing.** Every config file that uses one of the three
  fields has to change, JP's own included.
  The migration error makes the break loud, and each file still needs the edit.
- **`inherit` cannot be assigned.** `--cfg inherit=false` and `JP_CFG_INHERIT`
  fail, where both were accepted without effect.
- **Order matters for `config.load_paths`.** A file or assignment that adds a
  directory has to come before the name it helps find.
  A user who gets the order wrong sees only that the name was not found.
- **A file cannot declare itself a clean baseline.** This gives up the fourth
  workflow [RFD 038] lists.
  The command line has to say `--cfg NONE` each time, and because `NONE` also
  empties `config.load_paths`, such a file is named by its path.
- **The type split reaches every reader of the removed fields.** These are the
  file loader, the pipeline, the schema root, `jp config show`, and the config
  sent to plugins.
  A plugin outside this repository that reads `extends`, `inherit`, or
  `config_load_paths` from `init` stops finding them.
  No plugin in the repository reads them.

## Alternatives

### Keep run settings in `AppConfig` and guard each path

This is the design on `main`, and the one [PR #1462] extended.
It needs no change to the loader or the schema root.
Its cost is in [Motivation](#conversations-store-settings-that-describe-a-file):
every path that reads or writes conversation config has to remember the list,
and the ones that forget are found in review or by users.

### Two sections

`loader` would hold the file-only settings and `config` the assignable ones.
Each section then has one rule.
It was rejected because the difference is too narrow to justify two root-level
sections that both mean configuration management.

### Make file-only the rule of the section

A `config` section in which nothing can be assigned has no per-setting rule to
learn.
It rules out adding a search directory for one run, and a run setting that needs
a one-run override from `--cfg` or a variable set in CI, which the unknown-key
policy of T-1j1mmpq does.

### Read `config.load_paths` once

JP would read the directories once, from the implicitly loaded files and
`JP_CFG_*` variables, before it walks the `--cfg` list.
A `--cfg` file that sets the field would load with a notice, and an assignment
would fail.
The order of `--cfg` arguments would then never matter for a lookup.
`--cfg` arguments already apply from left to right ([RFD 008]), and a name that
comes before its directory fails with an error, so a fixed list avoids little.
It refuses a command that reads naturally, `jp q -c team-paths -c dev`.

### Apply `config.inherit` in the `--cfg` list

`config.inherit = false` in a file passed to `--cfg` has two possible meanings.
It could drop the `--cfg` arguments after the file, which discards what the user
typed.
It could stop the matches of the same name in later config roots, which is a new
feature without a request behind it.
Neither follows from what `inherit` is for, so the setting stays with the
implicitly loaded files.

### Fail on a run setting where it does not apply

A file passed to `--cfg` that sets `config.inherit` would fail to load.
That stops the person running the command, who often cannot edit the file.
It also refuses loading an implicitly loaded file by path, as in `jp q --cfg
NONE --cfg ./.jp/config.toml`.

### Keep the root-level fields

Keeping `extends`, `inherit`, and `config_load_paths` at the root avoids the
migration.
The type split would still work, with three special root keys in place of one.
A new run setting would then add another reserved root key each time, and
nothing in a file would show which keys a conversation ignores.

### Store run settings in conversations like any other field

A conversation would store run settings and fix them at creation, as it does
every other value, and `--cfg WORKSPACE` would refresh them.
That they would be fixed is not a cost, because it is how conversations work.
The cost that stands is that a conversation committed to Git would carry the run
settings of one person to another person, on whatever JP version that person
runs.
A setting that describes one run of one installation should not travel with a
conversation.

### `NONE` keeps run settings

`--cfg NONE --cfg dev` would then find `dev`.
`NONE` means no configuration, as `-u NONE` does in Vim ([RFD 038]), and each
setting kept under it is one more thing a clean start does not clean.
A file is one path away.

### Keep `loader.reset` and fix its edges

Each point in [Motivation](#motivation) could get a rule of its own: which roots
survive a reset, what a glob does, whether a conversation records it.
The reset would still be declared in one place and take effect in another, and
`--cfg NONE` already says the same thing where the user can see it.

## Non-Goals

- **Excluding a file from the `extends` tree of another file.** A separate
  design.
- **Designing `config.blocks`** (T-234j409).
- **Deciding what JP does with unknown config keys** (T-1j1mmpq).
- **Deciding whether the `--cfg` arguments of a plugin host apply to the queries
  it starts** (T-24a2j5s).
- **Changing the order in which an `extends` graph merges** (T-07vnc7t).

## Risks and Open Questions

### Narrowed `--cfg` sources

[RFD 142] lets a `--cfg` source be narrowed to one config path, as in `--cfg
dev:conversation.tools`.
Whether the `config.load_paths` of a narrowed file applies to the names after it
is for that RFD to say.

### The name `RunConfig`

`run` is already the key for the run policy of tools and command plugins
(`conversation.tools.<name>.run`).
The type name is provisional.

### The query draft

The configuration block of a query draft is checked for run settings where the
draft is parsed.
Once [RFD 080] moves the editor into the config pipeline, the check belongs
there.

## Implementation Plan

### Phase 1: Remove `loader.reset`

Remove the `[loader]` section and the entry-local reset in the pipeline, and
retire `loader.reset`.
Stored `Reset` events keep replaying.
Depends on the list of retired keys from [RFD 162], and on no other phase.

### Phase 2: Say where the three fields can be written

Refuse `extends` and `inherit` from `--cfg` and `JP_CFG_*` with the file-only
error, and print the notice for `inherit` in a file loaded with `--cfg`.
Let `jp config set` write all three fields to a config file, and refuse them
with `--id`.
Can be merged on its own.

### Phase 3: Split run settings into their own type

Add `RunConfig`, split each raw document in the file loader, and remove the
fields from `AppConfig`.
Read `load_paths` for name lookup and `list_configs` from the run settings.
Build the JSON Schema, the `jp init` output, and `jp config show` from the whole
document.
Delete `LOAD_TIME_ONLY` and the guards around it.
Add a stored-config fixture that still carries the root-level fields, with a
test that it loads.
Depends on phases 1 and 2.

### Phase 4: Apply `load_paths` in load order

Carry the directories through the walk of the `--cfg` list, so that a file or
assignment adds directories for the names after it, and reset them on
`WORKSPACE` and `NONE`.
List the names for `list_configs` from the directories a plugin request starts
with.
Depends on phase 3.

### Phase 5: Move the keys under `[config]`

Rename the three keys, retire the old names, and add the refusal message for
conversations.
Update JP's own config files, `docs/configuration.md`, and [RFD 079].
Depends on phase 3.

## References

- [RFD 008]: left-to-right processing of `--cfg` arguments.
- [RFD 035]: multi-root resolution of `--cfg <name>`.
- [RFD 038]: the reset keywords, and `loader.reset`.
- [RFD 079]: config sources and load order.
- [RFD 080]: the editor as a config source.
- [RFD 141]: conversations resolve from their stored config.
- [RFD 142]: scoped config sources.
- [RFD 144]: stored conversation format compatibility, which excludes stored
  config.
- [RFD 162]: the schema decides which config keys are known.
- [PR #1462]: the change whose review findings are listed in Motivation.
- T-1j1mmpq: unknown config keys.
- T-234j409: named config blocks.
- T-24a2j5s: whether the `--cfg` of a plugin host applies to its queries.
- T-07vnc7t: the merge order of an `extends` graph.
- `crates/jp_config/src/lib.rs`: the root fields of `AppConfig` and
  `PartialConfigDelta::delta`.
- `crates/jp_config/src/delta.rs`: `LOAD_TIME_ONLY`.
- `crates/jp_config/src/loader.rs`: `LoaderConfig`.
- `crates/jp_config/src/util.rs`: the `extends` walk and
  `load_loader_directives`.
- `crates/jp_cli/src/config_pipeline.rs`: `ConfigPipeline`, name lookup, and the
  entry-local reset.
- `crates/jp_cli/src/cmd/query/config.rs`: `persist_config_reset`.
- `crates/jp_cli/src/cmd/plugin/dispatch.rs`: `handle_list_configs`.
- `crates/jp_conversation/src/stream/storage.rs`: `to_parts`, which writes
  `base_config.json`.
- `crates/jp_conversation/src/compat.rs`: how a stored config is read.

[PR #1462]: https://github.com/dcdpr/jp/pull/1462
[RFD 008]: 008-ordered-tool-directives.md
[RFD 035]: 035-multi-root-config-load-path-resolution.md
[RFD 038]: 038-config-reset-keywords.md
[RFD 079]: 079-config-sources-and-load-order.md
[RFD 080]: 080-editor-as-a-config-source.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[RFD 142]: 142-scoped-config-sources.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 162]: 162-config-keys-are-decided-by-the-schema.md
[RFD 164]: 164-unknown-configuration-keys.md
