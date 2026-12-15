# RFD D35: Extends Overrides and Loader Namespace

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-05-09
- **Requires**: [RFD 079]
- **Extends**: [RFD 038]
- **Summary**: Gathers the settings that describe how JP reads its
  configuration under one `config` section that a conversation never stores, and
  adds entry-scoped exclusions to the `extends` tree of a `--cfg` entry.

## Summary

This RFD makes `config` the one section for settings about reading
configuration rather than about JP's behavior.
`extends` becomes `config.extends`, `inherit` becomes `config.inherit`, and
`config_load_paths` becomes `config.load_paths`, beside the existing
`config.unknown_fields`.
Nothing under `config` is stored in a conversation, and every field under it
except `config.unknown_fields` can only be set in a config file.

It also adds `config.extends_patches`, which excludes specific config files when
resolving the `extends` tree of one `--cfg` entry, and records why
`loader.reset` ([RFD 038]) was removed.

## Motivation

### One section for reading configuration

A handful of fields describe how JP reads its configuration files instead of
how JP behaves: `extends`, `inherit`, `config_load_paths`, and
`config.unknown_fields`.
They sit in three places today: three at the document root, one under
`[config]`, and, until recently, `reset` under `[loader]`.
They share two properties no other field has:

- **They are not conversation state.** A conversation pins the configuration it
  was created with, but these fields describe how one run reads its own files.
  A conversation's stored copy of them is either ignored (`extends` and
  `inherit` have already been acted on by the time a partial exists) or wrong
  (a stored `config.unknown_fields` would carry one person's policy to whoever
  continues a committed conversation, on whatever JP version they run).
  `config_load_paths` is stored in conversations today although nothing reads
  it from there.
- **Most only make sense in a file.** `extends` names paths relative to the file
  declaring it, and `inherit` stops the files after the one declaring it.
  `config_load_paths` from `--cfg` cannot affect name lookups in the same
  run ([RFD 079]), and from the environment it silently changes which file
  `--cfg dev` resolves to in every command of that shell.

One section with one rule (never stored) and one exception (which fields `--cfg`
and `JP_CFG_*` may set) is easier to learn than three places with different
rules.

### Excluding a file from an entry's `extends` tree

JP lets users compose named config files with `extends`.
A workspace can define a shared `dev` entry that extends other config files:

```toml
# .jp/config/entries/dev.toml
[config]
extends = [
    "../fragments/web-access.toml",
    "../fragments/local-context.toml",
]
```

A user may want to run `jp q -c dev` while excluding `web-access.toml` from that
entry in their private config.
Higher-precedence config can override merged field values, but cannot skip an
extended source when loading an entry.
When an extended source sets multiple fields, such as tool configuration and
prompt sections, overriding individual fields after the merge leaves the rest of
the source's settings in place.

Exclusion must operate at the source level and scope to a specific entry:
`jp q -c dev` skips `web-access.toml` while loading `dev`, whereas `jp q -c dev
-c fragments/web-access` still loads it when requested as its own entry.
Exclusion must also hold across transitive `extends` chains: if `dev.toml`
extends an intermediate file that extends `web-access.toml`, the file is still
excluded when loading `dev.toml`, without being excluded from every other entry
that shares the intermediate file.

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

[config.unknown_fields]
default = "notify"
```

| Current field           | New field               | Set from `--cfg` and `JP_CFG_*` |
| ----------------------- | ----------------------- | ------------------------------- |
| `extends`               | `config.extends`        | no                              |
| `inherit`               | `config.inherit`        | no                              |
| `config_load_paths`     | `config.load_paths`     | no                              |
| `config.unknown_fields` | `config.unknown_fields` | yes                             |
| (new)                   | `config.extends_patches`| no                              |

The meaning of each field is unchanged; only its place moves.

**Never stored.** No field under `config` is written to a conversation's base
config or to a config delta.
`jp config set --id` refuses them, and so does a query draft's config block,
with `"config.extends" is a global configuration field and cannot be embedded in
a conversation`.

**File-only.** A field that describes the file declaring it can only be set in
a config file, including a file passed to `--cfg` by path or name.
A `--cfg` key-value assignment or `JP_CFG_*` variable naming one fails with
"can only be set in a config file", whatever `config.unknown_fields` says.
`jp config set` writes them when its target is a file.

`config.unknown_fields` is the exception: `--cfg
config.unknown_fields.default=notify` is the one-run escape hatch from a strict
workspace, and `JP_CFG_CONFIG_UNKNOWN_FIELDS_DEFAULT=error` is how CI checks a
configuration strictly.
It describes the run rather than a file, so it is not file-only.

The fields that are file-only today (`extends`, `inherit`, `config_load_paths`)
keep that rule under their new names.

### Migration

The old root-level `extends`, `inherit`, and `config_load_paths` fail to load
with an error naming their replacement: `` `extends` moved to `config.extends` ``.
They are not left to `config.unknown_fields`: an ignored `extends` would load a
configuration without the files it meant to include, with only a notice to say
so.

### `NONE` is a clean slate

`--cfg NONE` loads no config file and reads no `JP_CFG_*` variable, so nothing
under `config` applies either, including `config.load_paths`.
A named entry such as `--cfg NONE --cfg dev` therefore has no search paths to be
found in.
To run with one file's configuration alone, name the file by its path:

```sh
jp q --cfg NONE --cfg ./minimal.toml
```

`NONE` keeping `config.*` was considered and rejected: `NONE` means "no
configuration", and a minimal file is one argument away.

### `loader.reset` is removed

[RFD 038] let a `--cfg` file declare `[loader] reset = "none"`, resetting the
configuration accumulated before it.
It was removed before this RFD, for these reasons:

- **It discarded run settings.** A reset emptied the accumulated partial,
  `[config]` included, so `jp -c committer` with `committer` declaring a reset
  silently ran under the default `config.unknown_fields`, whatever the workspace
  set.
- **It discarded other roots' patches.** `-c dev` merges `dev.toml` from every
  config root in order; a workspace `dev.toml` declaring a reset wiped a
  personal `dev.toml` from the user-global root without a word.
- **Globs and braces reset in file order.** With `--cfg 'personas/*.toml'`, a
  reset in `b.toml` discarded `a.toml`.
- **A persona could rewrite a conversation.** Continuing a conversation with an
  entry that resets recorded a `Reset` event, dropping the conversation's pinned
  values permanently, without the user writing anything that said so.
- **It was silent where it did not apply.** A `[loader]` section in
  `.jp/config.toml` or a `.jp.toml` did nothing and said nothing.

`NONE` and `WORKSPACE` remain, and say on the command line what they do.
A leftover `[loader]` section is an unknown key, and conversations that already
recorded a reset still replay it.

### Entry loading

This RFD uses **entry loading** for config loaded explicitly via `--cfg` (called
deferred loading in [RFD 079]).
An **entry** is a single config file resolved from a `--cfg <name>` argument.
When multi-root resolution matches multiple files for one argument, each
resolved file is a separate entry with its own source identity and `extends`
tree.

`config.extends_patches` applies only during entry loading; it does not affect
implicit base config loading.

### Extends patches

`config.extends_patches` defines entry-scoped exclusion rules:

```toml
[[config.extends_patches]]
within = { root = "workspace", path = ".jp/config/entries/dev.toml" }
exclude = [
    ".jp/config/fragments/web-access.toml",
]
```

`within` selects the concrete entry whose `extends` tree is patched, and
`exclude` lists the sources to skip anywhere in that tree.
Exclusion is entry-scoped and transitive: the rule above skips the workspace
`web-access.toml` anywhere in the workspace `dev.toml` entry's `extends` tree,
including through intermediate config files, without skipping `web-access.toml`
when it is loaded as its own entry or through another entry.

The name leaves room for an `include` field on the same rule (see
[Alternatives](#include-patches)).

### Source selectors

`within` uses a strict root-qualified source selector:

```toml
{ root = "workspace", path = ".jp/config/entries/dev.toml" }
```

`root` is one of the config roots used when resolving named `--cfg` files:

| Root             | Path base                      |
| ---------------- | ------------------------------ |
| `user-global`    | `<user-config-dir>/config/`    |
| `workspace`      | `<workspace-root>/`            |
| `user-workspace` | `<user-workspace-dir>/config/` |

`path` is relative to `root`; absolute paths and paths that escape the root are
rejected.
Selectors match against the normalized source identity after file resolution.

`exclude` entries are paths relative to `within.root`, because `config.extends`
only composes files within the same root.

### Exclude behavior

Given the rule above, JP behaves as follows:

| Invocation                            | Behavior                                                                         |
| ------------------------------------- | -------------------------------------------------------------------------------- |
| `jp q -c dev`                         | `web-access.toml` is excluded from the workspace `dev.toml` entry.               |
| `jp q -c dev -c fragments/web-access` | `web-access.toml` is excluded from `dev`, then loaded as its own entry.          |
| `jp q -c research`                    | `web-access.toml` loads if `research.toml` extends it.                           |
| `jp q -c dev -c research`             | `web-access.toml` is excluded from `dev`, but can still load through `research`. |

The rule applies through indirection:

```toml
# .jp/config/entries/dev.toml
[config]
extends = ["../bundles/standard.toml"]

# .jp/config/bundles/standard.toml
[config]
extends = ["../fragments/web-access.toml", "../fragments/local-context.toml"]
```

When the active entry is `dev.toml`, `web-access.toml` is skipped even though
the direct edge is `standard.toml -> web-access.toml`.
When `standard.toml` is reached through a different entry, `web-access.toml`
loads normally.

### Rule sources

Patches are read only from the implicitly loaded config files, once, when the
config pipeline is constructed, as `config.load_paths` is.
Being file-only, they cannot come from the environment, and patches in a `--cfg`
file do not affect `--cfg` resolution in the same invocation.
This avoids order-dependent behavior such as `jp q -c my-patches -c dev`, where
`my-patches` would otherwise affect only later entries.

### Loader model

`ConfigPipeline::new` extracts `config.extends_patches` from the base partial and
passes the rules into `resolve_cfg_args`.
Resolved file arguments keep their source identity alongside the loaded partial:

```rust
struct ResolvedCfgEntry {
    identity: Option<ConfigSourceIdentity>,
    path: Utf8PathBuf,
    partial: PartialAppConfig,
}
```

Named `--cfg` entries receive an identity after `find_file_in_load_path`
resolves them.
Explicit filesystem paths receive an identity only when they normalize under a
known config root; paths outside known roots still load, but carry no active
entry identity for patch matching.

The `extends` walk takes an optional patch context containing the active entry
identity, the base-layer rules, and the known roots.
Implicit config loading passes no context.
For each extended source candidate, JP normalizes the path, skips it if it
matches the active entry's `exclude` list, and otherwise loads it according to
its `before` or `after` strategy.
When an `extends` entry uses a glob, each matched file is checked individually;
`within` and `exclude` do not support globs and must name concrete files.

### Named config blocks

T-234j409 proposes `config.blocks.<name>`: named configurations inside one file,
loadable with `--cfg` as if each were a file.
Blocks belong in this section by the same rule: a block's definition is never
stored, and only the values a `--cfg` selection applies reach the run, as with a
file.
This RFD reserves `config.blocks` for that design without defining it.

## Drawbacks

Moving three root-level fields is a breaking change to every config file that
uses them, including JP's own.
The migration error makes the breakage loud rather than silent, but each file
still needs editing.

`config` holds two kinds of field, file-only and not.
The rule fits in one sentence and the refusal names it, but it is still one
exception to learn.

Entry-scoped patches introduce action at a distance: a base-layer config file
can alter how a separate entry's `extends` tree resolves.
Explicit `within` selectors and structured diagnostics are needed to keep this
traceable.

## Alternatives

### A separate `loader` section

An earlier revision of this RFD moved the file directives under `[loader]` and
left `config.unknown_fields` under `[config]`.
That gives each section one rule, `loader` file-only and `config` assignable,
but splits closely related settings across two root-level sections that both
mean "configuration management".
The single exception in one section was preferred over two sections.

### All of `config` file-only

Making `config.unknown_fields` file-only too would leave `config` with no
exception.
It loses the one-run escape hatch and the environment variable CI uses, for a
consistency gain the refusal message already provides.

### Keep root-level fields

Keeping `extends`, `inherit`, and `config_load_paths` at the root avoids the
migration, but leaves load-time directives mixed with application settings, and
keeps `config_load_paths` in conversations.

### Target-only source exclusion

Excluding a source globally without a `within` selector suppresses it from every
entry and intermediate file that extends it, and blocks an explicit `-c
fragments/web-access` load unless direct entries are special-cased.

### Include patches

A patch could also inject sources into another entry's `extends` tree:

```toml
[[config.extends_patches]]
within = { root = "workspace", path = ".jp/config/entries/dev.toml" }
include = [
    { path = ".jp/config/fragments/local-dev.toml", strategy = "after" },
]
```

Injecting sources needs more design around ordering, placement, and cross-root
behavior.
This RFD reserves the `include` field without defining it.

### Edge-scoped exclusion

An edge-scoped rule would match a direct `(parent, child)` pair in the `extends`
graph.
That breaks when an intermediate file is introduced between an entry and a
fragment, and excluding the edge on the intermediate file would affect every
other entry that extends it.

### Field-level removal

Removing individual prompt sections or tools by identity requires the user to
know every field an extended source contributes, and silently becomes
incomplete when the source adds another.

## Non-Goals

- Include patches for `config.extends`.
- Wildcards, omitted roots, or path-only selectors for `within`.
- Cross-root excludes.
- A global source denylist.
- Field-level tombstones or vector element removal.
- Designing `config.blocks` (T-234j409).

## Risks and Open Questions

**Diagnostics.** Skipping a file in an `extends` tree is invisible unless
reported.
Future `jp config explain` work ([RFD 060]) should surface patches and the
sources they skipped.

**Rule merge behavior.** `config.extends_patches` rules accumulate across base
layers with order-preserving deduplication.
This RFD does not provide a way for a higher-precedence layer to remove an
inherited rule.

**Shared root vocabulary.** D61 (Root-Qualified Extends Paths) uses the same `{
root, path }` shape as a locator inside `config.extends`.
Both should share one type and one `root` enum.

**RFD 070 attribution.** [RFD 070] attributes fields from extended files to
their parent `--cfg` source in claim history, so `-C` cannot revert a single
extended file without reverting the parent entry.
`-C` reverts claims in conversation history, whereas `config.extends_patches`
patches the `extends` graph at load time.

## Implementation Plan

Already done, on the way to this RFD:

- `loader.reset` removed.
- `extends`, `inherit`, and `config_load_paths` refused from `--cfg` and
  `JP_CFG_*`, and written by `jp config set` to a file target.
- `[config]` kept out of conversations: never in a delta, refused by `jp config
  set --id` and by a query draft's config block.

Remaining:

1. Move `extends`, `inherit`, and `config_load_paths` to `config.extends`,
   `config.inherit`, and `config.load_paths`, keeping the file-only rule.
2. Fail to load a file that sets the old root-level names, naming the
   replacement.
3. Drop `config_load_paths` from stored conversation configs on read, as
   `jp_conversation::compat` does for other removed fields.
4. Add `config.extends_patches`, source selectors, and config-root identifiers
   to `jp_config`.
5. Extract the patches from the base partial in `ConfigPipeline::new` and pass
   them into `resolve_cfg_args`, tracking source identities per resolved entry.
6. Thread an optional patch context through the `extends` walk, filtering
   excluded sources across direct entries, globs, and both strategies.
7. Add tests for direct exclusion, indirection, globs, `strategy = "after"`,
   an explicit later `-c fragments/web-access`, another entry extending the same
   source, multi-root `--cfg dev` where only one entry is patched, explicit paths
   inside and outside known roots, invalid and unmatched selectors, and rule
   accumulation.
8. Update [RFD 079], `docs/configuration.md`, and JP's own config files.

## References

- [RFD 035]: multi-root config load path resolution.
- [RFD 038]: config reset keywords and the removed `loader.reset`.
- [RFD 060]: config explain.
- [RFD 070]: negative config deltas and `-C` claim attribution.
- [RFD 079]: config sources and load order.
- T-1j1mmpq: unknown configuration keys and `config.unknown_fields`.
- T-234j409: named config blocks.
- `crates/jp_cli/src/config_pipeline.rs`: `ConfigPipeline::new` and
  `resolve_cfg_args`.
- `crates/jp_config/src/util.rs`: the `extends` walk.

[RFD 035]: ../035-multi-root-config-load-path-resolution.md
[RFD 038]: ../038-config-reset-keywords.md
[RFD 060]: ../060-config-explain.md
[RFD 070]: ../070-negative-config-deltas.md
[RFD 079]: ../079-config-sources-and-load-order.md
