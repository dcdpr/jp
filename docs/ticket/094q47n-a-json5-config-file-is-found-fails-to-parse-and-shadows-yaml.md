# A `.json5` config file is found, fails to parse, and shadows `.yaml`

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-27
- **Label**: package=jp_config
- **Label**: type=bug

JP probes for configuration files with the extensions `toml`, `json`, `json5`,
`yaml`, `yml`, in that order (`crates/jp_config/src/util.rs:22` and
`crates/jp_config/src/fs.rs:18`).

The loader that parses them does not handle JSON5.
Its JSON format accepts `json` and `jsonc` only
(`crates/contrib/schematic/src/config/formats/json.rs:15-19`), so a
`config.json5` file is found by the probe and then fails with
`NoMatchingFormat`.

The shadowing is the worse half.
`json5` is probed before `yaml`, so an unparseable `config.json5` also hides a
perfectly good `config.yaml` sitting next to it.
The user sees a parse error naming a file they may not have known was being
read.

The two halves of the crate disagree about this.
`jp_config::fs::Format` *does* handle JSON5, via `serde_json5`
(`crates/jp_config/src/fs.rs:113`), which is presumably why the extension is in
the probe list at all.
So `ConfigFile` can read JSON5 while the implicit-loading path cannot.

## Options

1. **Drop `json5` from both probe lists.** Two constants, `util.rs:22` and
   `fs.rs:18`.
   A `.json5` file then goes unnoticed rather than breaking the directory it
   sits in.
   Smallest fix.
2. **Register a JSON5 format in schematic.** `serde_json5` is already a
   dependency.
   Makes the probe list honest instead of trimming it.
3. **Add `jsonc` to the probe list.** The reverse gap: `config.jsonc` parses
   fine but is never found, so it is only reachable through an explicit `--cfg
   @path.jsonc`.

Pick 1 or 2 depending on whether JSON5 is worth supporting; 3 closes the
opposite mismatch either way.

## Context

Recorded as a known caveat in RFD 079's "File extensions" section, and now
carried as a warning in `docs/configuration.md` under "File Formats".
Found again while checking that document against the code.
Deleting the warning from the user documentation is part of fixing this.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T15:21:59Z

Took option 2, registering the format.

The deciding evidence is inside the crate rather than a preference: `jp_config`
already depends on `serde_json5` and already parses JSON5 in
`ConfigFile::deserialize`, so the explicit `ConfigFile` path could read JSON5
while the implicit loader could not.
Option 1 would have stranded that half, leaving `Format::Json5` reachable only
through an explicit path.
Option 2 finishes a decision the crate had already made, and is strictly
additive, so nothing that works today changes.

The format lives in `jp_config`, not in `schematic`: a private `Json5Format`
implementing `SourceFormat`, registered by a new `config_loader()` helper that
replaces the three bare `ConfigLoader::<AppConfig>::new()` call sites in
`util.rs`.
Schematic supplies the mechanism; which formats JP accepts is `jp_config`'s
call, and `serde_json5` stays where it already was.

One correction to the description: `CONFIG_FILE_EXTENSIONS` is a single constant
in `fs.rs` now, which `util.rs` imports.
There are not two lists.

Tests in `crates/jp_config/src/util_tests.rs`:
`test_load_partial_at_path_reads_json5` uses a file whose every line is JSON5
and none of it JSON (comment, unquoted key, single-quoted string, trailing
comma), so it cannot pass by being accidentally valid JSON;
`test_json5_does_not_break_a_lookup_that_also_has_yaml` reproduces the reported
shadowing.
Both watched fail with `NoMatchingFormat { ext: "json5" }` first.

Docs done: the warning is gone from `docs/configuration.md`, and RFD 079's
caveat is replaced.

Option 3 is still open.
`jsonc` parses but is not probed, so a `config.jsonc` is reachable only through
an explicit `--cfg @path`.
It needs a `Format::Jsonc` variant alongside the probe entry, which is its own
change; the RFD 079 paragraph that replaced the caveat now records it.
