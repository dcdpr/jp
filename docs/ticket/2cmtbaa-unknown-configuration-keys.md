# Unknown Configuration Keys

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: tracking-rfd=164
- **Label**: type=tracking

Tracking ticket for [RFD 164].

## Implementation plan

- [ ] **Add the unknown_fields setting and check**: Adds `config.unknown_fields`
      as a run setting settable via `--cfg` and `JP_CFG_*`, with `default`,
      `overrides`, precedence rules, the schema marker, and built-in `error`
      entries.
      Unknown paths from files, `--cfg`, and env vars are checked once per run
      with once-per-process notices, the default changes from failing to
      `notify`, and `jp config set` stays strict.
      Depends on RFD 162 (T-2cmt3a8) and on phases 3 and 5 of RFD 163
      (T-2cmt8zq).
- [ ] **Handle unknown keys in environment variables**: Reports the unknown tail
      of a variable name as one segment and matches overrides against it under
      any split at `_`.
      Refuses an override path spelled in a variable name and points to the JSON
      form.
      Depends on phase 1.
- [ ] **Check the query draft configuration block**: Checks the query draft
      configuration block, reopens the editor on a rejected key, and keeps a
      saved draft as written.
      Depends on phase 1.
- [ ] **Check configuration in plugin hosts**: A host keeps its previous
      configuration when a reload has a rejected key, and the `cfg` list of a
      plugin request is checked.
      Depends on phase 1.
- [ ] **Skip unknown label vocabulary fields**: The label vocabulary skips and
      logs unrecognized fields, and `jp ticket check` and `jp wiki check` report
      them.
      Can be merged on its own.
- [ ] **Document the setting**: Documents `config.unknown_fields` in
      `docs/configuration.md`, including what `error` costs.

[RFD 164]: ../rfd/164-unknown-configuration-keys.md
