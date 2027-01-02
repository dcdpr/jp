# RFD D35: Entry-Scoped Extends Patches

- **Status**: Draft
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-23
- **Extends**: [RFD 163]
- **Summary**: Excludes named config files from the `extends` tree of one
  `--cfg` entry with a `config.extends_patches` run setting.

## Summary

`config.extends_patches` excludes specific config files when JP resolves the
`extends` tree of one `--cfg` entry.
A patch names the entry it applies to and the files to skip anywhere in the tree
of that entry.
The same files still load when they are requested as an entry of their own or
reached through another entry.

## Motivation

JP lets users compose named config files with `config.extends` ([RFD 163]).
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
the settings of that source in place.

Exclusion must operate at the source level and scope to a specific entry.
`jp q -c dev` skips `web-access.toml` while loading `dev`, whereas `jp q -c dev
-c fragments/web-access` still loads it when requested as its own entry.

Exclusion must also hold across transitive `extends` chains.
If `dev.toml` extends an intermediate file that extends `web-access.toml`, the
file is still excluded when loading `dev.toml`, without being excluded from
every other entry that shares the intermediate file.

## Design

### Entry loading

This RFD uses **entry loading** for config loaded explicitly via `--cfg` (called
deferred loading in [RFD 079]).
An **entry** is a single config file resolved from a `--cfg <name>` argument.
When multi-root resolution matches multiple files for one argument, each
resolved file is a separate entry with its own source identity and `extends`
tree.

`config.extends_patches` applies only during entry loading.
It does not affect implicit config loading.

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
Exclusion is entry-scoped and transitive.
The rule above skips the workspace `web-access.toml` anywhere in the `extends`
tree of the workspace `dev.toml` entry, including through intermediate config
files.
It does not skip `web-access.toml` when that file is loaded as its own entry or
through another entry.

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

`path` is relative to `root`, and absolute paths and paths that escape the root
are rejected.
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

`config.extends_patches` is a run setting ([RFD 163]).
It can be written in an implicitly loaded config file, or in a file that one of
them extends.
JP reads the patches once, before it walks the `--cfg` list.

A patch in a file passed to `--cfg` does not apply.
The file loads, and JP names the setting and the file on stderr, as it does for
any run setting written where it does not apply ([RFD 163]).
A `--cfg` assignment or a `JP_CFG_*` variable that sets patches fails.

`config.load_paths` applies from where it is set in the `--cfg` list, and
patches do not, because the wrong order fails differently.
A name that is looked up before its directory is added is not found, and the
command stops.
An entry that is loaded before its patch, as in `jp q -c dev -c my-patches`,
loads unpatched, and nothing says so.

Under `--cfg NONE`, no implicitly loaded file is read, so no patch applies.

### Loader model

`ConfigPipeline::new` takes `config.extends_patches` from the run settings of
the implicitly loaded files and passes the rules into `resolve_cfg_args`.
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
known config root.
Paths outside known roots still load, but carry no active entry identity for
patch matching.

The `extends` walk takes an optional patch context containing the active entry
identity, the rules, and the known roots.
Implicit config loading passes no context.
For each extended source candidate, JP normalizes the path, skips it if it
matches the `exclude` list of the active entry, and otherwise loads it according
to its `before` or `after` strategy.

When an `extends` entry uses a glob, each matched file is checked individually.
`within` and `exclude` do not support globs and must name concrete files.

## Drawbacks

Entry-scoped patches introduce action at a distance: an implicitly loaded config
file can alter how the `extends` tree of a separate entry resolves.
Explicit `within` selectors and structured diagnostics are needed to keep this
traceable.

## Alternatives

### Target-only source exclusion

Excluding a source globally without a `within` selector suppresses it from every
entry and intermediate file that extends it, and blocks an explicit `-c
fragments/web-access` load unless direct entries are special-cased.

### Include patches

A patch could also inject sources into the `extends` tree of another entry:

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
know every field an extended source contributes, and silently becomes incomplete
when the source adds another.

## Non-Goals

- Include patches for `config.extends`.
- Wildcards, omitted roots, or path-only selectors for `within`.
- Cross-root excludes.
- A global source denylist.
- Field-level tombstones or vector element removal.

## Risks and Open Questions

### Diagnostics

Skipping a file in an `extends` tree is invisible unless reported.
Future `jp config explain` work ([RFD 060]) should surface patches and the
sources they skipped.

### Rule merge behavior

`config.extends_patches` rules accumulate across the implicitly loaded files
with order-preserving deduplication.
This RFD does not provide a way for a higher-precedence file to remove an
inherited rule.

### Patches in the `--cfg` list

A patch describes the run, and [RFD 163] lets a run setting of that kind be
written in the `--cfg` list.
This RFD keeps patches to the implicitly loaded files, for the reason in [Rule
sources](#rule-sources).
The alternative applies patches in load order, and reports a patch that no later
entry matched.

### Shared root vocabulary

[RFD D61] uses the same `{ root, path }` shape as a locator inside
`config.extends`.
Both should share one type and one `root` enum.

### RFD 070 attribution

[RFD 070] attributes fields from extended files to their parent `--cfg` source
in claim history, so `-C` cannot revert a single extended file without reverting
the parent entry.
`-C` reverts claims in conversation history, whereas `config.extends_patches`
patches the `extends` graph at load time.

## Implementation Plan

1. Add `config.extends_patches`, source selectors, and config-root identifiers
   to `jp_config`, as a run setting read from the implicitly loaded files.
2. Take the patches from the run settings of the implicitly loaded files in
   `ConfigPipeline::new` and pass them into `resolve_cfg_args`, tracking source
   identities per resolved entry.
3. Thread an optional patch context through the `extends` walk, filtering
   excluded sources across direct entries, globs, and both strategies.
4. Add tests for direct exclusion, indirection, globs, `strategy = "after"`, an
   explicit later `-c fragments/web-access`, another entry extending the same
   source, multi-root `--cfg dev` where only one entry is patched, explicit
   paths inside and outside known roots, invalid and unmatched selectors, and
   rule accumulation.
5. Update [RFD 079] and `docs/configuration.md`.

## References

- [RFD 035]: multi-root config load path resolution.
- [RFD 060]: config explain.
- [RFD 070]: negative config deltas and `-C` claim attribution.
- [RFD 079]: config sources and load order.
- [RFD 163]: the `config` section and run settings.
- [RFD D61]: root-qualified `extends` paths.
- `crates/jp_cli/src/config_pipeline.rs`: `ConfigPipeline::new` and
  `resolve_cfg_args`.
- `crates/jp_config/src/util.rs`: the `extends` walk.

[RFD 035]: ../035-multi-root-config-load-path-resolution.md
[RFD 060]: ../060-config-explain.md
[RFD 070]: ../070-negative-config-deltas.md
[RFD 079]: ../079-config-sources-and-load-order.md
[RFD 163]: ../163-config-section-for-run-settings.md
[RFD D61]: D61-root-qualified-extends-paths.md
