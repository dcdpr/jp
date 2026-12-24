# Apply --cfg and CLI shortcut flags in command-line order

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: relevant-rfd=008
- **Label**: relevant-rfd=079
- **Label**: type=pre-rfd

RFD 079 orders the last config layers as step 13, `--cfg` and `--no-cfg`
directives left to right, then step 14, the command's shortcut flags (`--model`,
`--reasoning`, `--tier`, ...), through `IntoPartialAppConfig::apply_cli_config`.
A shortcut flag therefore always wins over a `--cfg` on the same command line,
wherever the two appear.

```sh
jp q --tier flex --cfg assistant.request.stream_idle_timeout_secs=30 "..."
```

`--tier flex` raises `stream_idle_timeout_secs` to at least 900s.
It runs after `--cfg`, so the result is 900 and the user's explicit 30 is
silently overwritten.
The same holds for any shortcut flag whose effect overlaps a key the user also
sets with `--cfg`.

## Proposal

Merge steps 13 and 14 into one stream applied in the order the arguments appear,
as RFD 008 already does for `--tool`/`--no-tool` and step 13 does for `--cfg`.
A `--cfg` after a shortcut flag overrides the flag's value; a shortcut flag
after `--cfg` overrides `--cfg`.

This changes the load order documented in RFD 079, so it needs an RFD that
amends 079 rather than an implementation ticket.

## Questions for the RFD

- Some flags read the partial to decide what to write, so moving them changes
  their meaning, not just their precedence.
  `--auth` updates the auth chain for the provider of the currently selected
  model, so `--auth X --cfg assistant.model.id=google/...` would target the
  previous provider before `--cfg` switches it.
  `--tier flex` raises the timeout only when the current value is lower.
  These flags must either defer reading the partial until all arguments are
  applied, or document that they read the state at their command-line position.
- clap exposes argument positions through `ArgMatches::indices_of`; every flag
  handled by `apply_cli_config` needs its position carried through
  `Commands<Parsed>` and `settle`.
- Only `--cfg` runs before conversation selection:
  `partial_without_conversation` applies it to resolve
  `conversation.default_id`, while shortcut flags are settled and applied once,
  after the conversation layer (`resolve_config`).
  The RFD has to say whether the pre-resolution pass stays `--cfg`-only or runs
  the interleaved stream; shortcut flags do not affect `default_id`.
  RFD 079's note that steps 13 and 14 both run twice does not match this and
  needs correcting in the same amendment.
- RFD 060 (Config Explain) records which flag set a value via `CliRecorder`; an
  interleaved stream changes what it reports as the winning source.
