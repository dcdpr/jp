# `jp config fmt --all` is accepted and then ignored

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-08-27
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: type=bug

`jp config fmt --all` parses, exits zero, and does exactly what `jp config fmt`
does.

The flag is declared on `Fmt` (`crates/jp_cli/src/cmd/config/fmt.rs:17-19`) and
never read.
`Fmt::run` branches on one thing: whether `self.target` differs from
`Target::default()`.
With no target flag it formats all four targets (workspace, user-workspace,
user-global, cwd); with one it formats that one.
`self.all` appears nowhere in the body.

## Options

1. **Remove the flag.** A bare `jp config fmt` already formats every
   configuration file that applies to the workspace, which is what `--all`
   promises.
   Subtractive, no behavior change.
2. **Make the default narrow and `--all` broad.** Format only the workspace file
   by default, matching `jp config set`, and require `--all` for the other
   three.
   This is what the flag's name implies, and it would make `fmt`'s default
   consistent with `set`'s.

Option 1 is the safer call.
Option 2 silently shrinks what an existing `jp config fmt --check` in CI
verifies, and the broad default is the more useful one for a formatter.

## Context

Found while rewriting `docs/configuration.md` against the code.
The flag was never documented, so nothing user-facing depends on it yet.
That makes this the cheapest moment to delete it.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T17:25:49Z

Took **option 1**: the flag is gone.
`jp config fmt --all` is now refused rather than accepted and ignored.

Option 2 was not close.
A default that formats only the workspace file would silently shrink what an
existing `jp config fmt --check` verifies in CI, and a formatter whose default
misses three of the four files it knows about is the wrong default.
The description already reaches that conclusion; nothing found while fixing it
argued the other way.

Docs needed no change — as the Context section says, the flag was never
documented.
`docs/configuration.md` already spells the usage as `jp config fmt [--check]
[--user-global | --user-workspace | --cwd]`.

## Why this needed a test at all

A `clap` field is written by the generated parser whether or not the command
body reads it, so an inert flag is never dead code and never draws a warning.
That is why this one survived: nothing but a test of the parsed surface can
catch it.
`fmt_has_no_all_flag` is that test, and it was watched fail with the flag
restored.

The target selection moved into `Fmt::targets()` so the claim that makes the
flag redundant is assertable without a `Ctx`: two tests pin that a bare run
covers all four targets and that a named target covers only itself.
Testing it through `run` is not currently possible — the `user_global` target
resolves through `std::env::home_dir()`, so an end-to-end test would read and
write the developer's real `~/.config/jp/config.toml`.
