# Keep cargo_update from moving edges it was not asked to

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=tooling
- **Label**: type=enhancement

`cargo update -p <pkg>` changes the `windows-sys` dependency edge of six
unrelated packages, even when it updates nothing.
A no-op `cargo update -p gemini_client_rs` ("Locking 0 packages") produced this
diff:

| Package              | Before | After  |
| -------------------- | ------ | ------ |
| `dirs-sys` 0.5.0     | 0.61.0 | 0.59.0 |
| `errno` 0.3.14       | 0.61.0 | 0.59.0 |
| `quinn-udp` 0.5.14   | 0.60.2 | 0.59.0 |
| `rustix` 1.1.2       | 0.61.0 | 0.59.0 |
| `tempfile` 3.22.0    | 0.61.0 | 0.59.0 |
| `winapi-util` 0.1.11 | 0.61.0 | 0.59.0 |

Each of them accepts a range spanning several semver-incompatible `windows-sys`
releases (`>=0.52, <0.62`, `>=0.48.0, <=0.61.*`, or `>= 0.59.0`), and the lock
already holds 0.52, 0.59, 0.60, and 0.61 for other crates' exact requirements.
The Cargo book leaves the choice between them to "other constraints or
heuristics".
A full `cargo update` picks the highest, as #1315 did for these same six edges;
any `cargo update -p` picks 0.59.
Both resolve and build, and only Windows targets compile them, but every
targeted update carries the six lines into its diff, and someone has to notice
and revert them.

Cargo has no flag to keep these edges, and a direct `windows-sys` dependency in
the workspace constrains only our own crates.

## Proposal

After the update, `cargo_update` (`.config/jp/tools/src/cargo/update.rs`)
restores any dependency edge that Cargo changed on an unrequested package, so
the lockfile diff shows only the requested change.

An edge is restored only when all of these hold:

- The package that owns it has the same `[[package]]` entry (name, version,
  source, checksum) before and after.
  A package whose own version changed as part of the requested update keeps
  Cargo's new resolution.
- The edge's earlier target is still in the lockfile after the update.
  If Cargo dropped that version entirely, the edge is left unchanged, because
  restoring it would require re-adding the removed package entry.
- The owning package is not one of the requested packages.

After restoring, the tool runs a cargo command with `--locked` (`cargo metadata
--locked --format-version=1` or similar).
If Cargo rejects the restored lockfile, the tool reverts to Cargo's lockfile and
reports that the restore was skipped.

The report lists each restored edge, so a restore is never silent, and prints
the diff between the original and final lockfiles.

- [ ] Compare the two lockfiles as a pure function over their text, returning
      the edges to restore
- [ ] Restore those edges, verify with `--locked`, and fall back to cargo's
      lockfile on rejection
- [ ] Name every restored edge in the tool's report
- [ ] Unit-test the comparison: the six-edge `windows-sys` case, an edge whose
      owning package changed version, an edge whose earlier target was removed,
      and an edge on a requested package
