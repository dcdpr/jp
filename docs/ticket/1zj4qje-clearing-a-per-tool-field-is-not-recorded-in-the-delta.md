# Clearing a per-tool field is not recorded in the delta

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_config
- **Label**: relevant-rfd=070
- **Label**: type=bug

A config delta records a cleared field in `unsets` only when its
`delta_with_unsets` uses the `_at` form (`delta_opt_at`,
`delta_opt_partial_at`).
A field diffed with plain `delta_opt` loses the clear: `delta_opt(Some(x),
None)` returns `None`, which the fold reads as "no change", so the conversation
keeps `x`.

That is harmless for a field whose resolved type is concrete, because a resolved
config always holds a value for it and both sides of a real delta arrive
resolved.
It loses data for a field whose resolved type is `Option<T>`.

`PartialToolConfig::delta_with_unsets`
(`crates/jp_config/src/conversation/tool.rs`) uses plain `delta_opt` for seven
such fields: `summary`, `description`, `examples`, `run`, `format`, `result`,
and `cancellation_response`.
Each is `Option` on the resolved `ToolConfig`, where `None` means "use the
`conversation.tools.'*'` default".
So on an existing conversation:

```sh
jp query --cfg 'conversation.tools.fs_modify_file.run:=null' ...
```

resolves `run` to `None` for that turn, records no unset, and the next turn runs
the tool with its old `run` mode again.
`source` also uses `delta_opt`, but every tool must have a source, so it cannot
arrive cleared.

## Why the law sweep misses it

`clearing_any_field_survives_a_fold` in
`crates/jp_config/src/delta/law_tests.rs` checks exactly this law for every path
in `AppConfig::fields()`.
Per-tool fields live under a map key (`conversation.tools.<name>.*`), which
`fields()` does not enumerate, so the sweep never reaches them.
The same blind spot covers any other map whose entries carry optional scalars.

## The convention, unwritten

The rule the code follows elsewhere is: a field gets the `_at` form when its
resolved type is optional.
Nothing states it, and the `'*'` defaults block (`PartialToolsDefaultsConfig`)
shows why it is easy to get wrong in review: there every scalar is concrete when
resolved, so plain `delta_opt` is correct, but it reads as an omission next to
the per-tool block.

- [ ] Switch the seven per-tool fields above to `delta_opt_at`.
- [ ] Extend the sweep to map entries: populate one named entry in each keyed
      map (at least `conversation.tools`) and walk its fields the way `fields()`
      walks the root.
- [ ] Write the convention down where an implementer of `delta_with_unsets` will
      read it, on the trait method in `crates/jp_config/src/delta.rs`.
- [ ] Add a regression test: a per-tool `run` cleared in one delta resolves to
      the `'*'` default after the fold.

Related: T-0kwgqkx (`jp config set` never records a clear), T-0gqh7z7 (cleared
fields refilled from the file layer, fixed).
