# A permanently approved `$PATH` plugin is refused under `--no-interactive`

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Implements**: 077
- **Label**: client=cli
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: package=jp_plugin
- **Label**: type=bug

## What happens

`check_run_policy` (`crates/jp_cli/src/cmd/plugin/dispatch.rs`) offers three
answers when it finds an unapproved plugin on `$PATH`:

```
y - run this time
Y - run and remember permanently
n - deny
```

Answering `Y` calls `registry::save_approval`, which records the binary's path
and SHA-256 in `$XDG_DATA_HOME/jp/plugin-approvals.json`.

That record is then consulted only inside the interactive branch:

```rust
RunPolicy::Ask => {
    if !interactive {
        return Err(cmd::Error::from(format!(
            "plugin `jp-{name}` found on $PATH but requires approval. ..."
        )));
    }

    // Check existing permanent approvals.
    if let Some(approvals) = registry::load_approvals()
        && let Some(approved) = approvals.approved.get(name)
        && approved.path == binary_path
        && registry::sha256_file(binary_path).is_ok_and(|sha| sha == approved.sha256)
    {
        return Ok(());
    }
    ...
}
```

So the approval is honoured only in the session that can ask anyway, and refused
in the one that cannot.
A user who answered `Y` in a terminal still gets told to "set
`plugins.command.<name>.run = \"unattended\"` in config, or run `jp <name>` in a
terminal" the moment the same plugin is invoked from a script, from CI, or with
output piped.

Reachable through `ctx.term.interactive`, which is false whenever stdout is not
a terminal, not only under an explicit `--no-interactive`.

## Why this is not just a reorder

Moving the approval lookup above the `!interactive` guard is a twelve-line
change, and it makes the prompt mean what it says.
It also widens what an unattended run will execute on the strength of a
standalone file — and that is the mechanism [RFD 077] explicitly rejected:

> ### Standalone approval file
>
> The initial Phase 3 implementation stored plugin approvals in a separate
> `$XDG_DATA_HOME/jp/plugin-approvals.json` file, tracking binary path and
> checksum per approved plugin.
>
> Rejected because:
>
> - Does not participate in config inheritance.
>   Can't deny a plugin per-workspace.
> - Separate persistence mechanism to maintain alongside the config system.
> - ...

Its Phase 1 checklist includes "Remove the standalone approval file system", and
that phase is checked off as done.
The file system is still there: `PluginApprovals` and `ApprovedPlugin` in
`jp_plugin::registry`, `load_approvals` / `save_approval` / `APPROVALS_FILE` in
`jp_cli::cmd::plugin::registry`, and the `Y` answer in the prompt above.
So the RFD and the code disagree about whether this mechanism exists at all.

## Directions

1. **Finish the deletion.** Drop `plugin-approvals.json`, the two types, the two
   functions, and the `Y` option, leaving `y` / `n`.
   A user who wants a plugin to run unattended writes
   `plugins.command.<name>.run = "unattended"`, which is what RFD 077 says.
   Costs the one-keystroke workflow, and a user with an existing approvals file
   silently loses it.

2. **Keep it and make it coherent.** Move the approval lookup above the
   `!interactive` guard.
   Then correct RFD 077: unstrike the Phase 1 bullet and replace the
   "Alternatives" entry with a description of how the file and the `run` policy
   compose.

Direction 1 matches the written decision; direction 2 matches what users of the
`Y` answer already believe.
Either way the RFD and the code should stop disagreeing.

## Acceptance criteria

- A single answer to "does `plugin-approvals.json` exist?", reflected in both
  `jp_cli::cmd::plugin` and RFD 077's implementation plan.
- If the file survives: a test that a recorded approval (matching path and
  digest) lets a `$PATH` plugin run with `interactive = false`, and that a
  digest that no longer matches still refuses.
- If it does not: a test that the `Ask` prompt offers only `y` and `n`, and a
  release note for the removed file.

[RFD 077]: ../rfd/077-plugin-configuration-and-trust-policy.md
