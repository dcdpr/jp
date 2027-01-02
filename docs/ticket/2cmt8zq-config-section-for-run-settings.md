# Config Section for Run Settings

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: tracking-rfd=163
- **Label**: type=tracking

Tracking ticket for [RFD 163].

## Implementation plan

- [ ] **Remove `loader.reset`**: Removes the `[loader]` section and the
      entry-local reset in the pipeline, and retires `loader.reset`.
      Stored `Reset` events keep replaying.
      Depends only on the retired-keys list from RFD 162 (T-2cmtc5v, and
      T-2cmtdsh for the error in a config file).
- [ ] **Enforce where the three fields can be written**: Refuses `extends` and
      `inherit` from `--cfg` and `JP_CFG_*`, and prints a notice for `inherit`
      in a file loaded with `--cfg`.
      `jp config set` writes all three fields to a config file and refuses them
      with `--id`.
      Can be merged on its own.
- [ ] **Split run settings into `RunConfig`**: Adds the `RunConfig` type, splits
      each raw document in the file loader, and removes the fields from
      `AppConfig`.
      Name lookup and `list_configs` read `load_paths` from run settings, the
      JSON Schema, `jp init`, and `jp config show` use the whole document, and
      `LOAD_TIME_ONLY` and its guards are deleted.
      Adds a stored-config fixture test.
      Depends on phases 1 and 2.
- [ ] **Apply `load_paths` in load order**: A `--cfg` file or assignment adds
      search directories for later `--cfg <name>` lookups, and `WORKSPACE` and
      `NONE` reset them.
      `list_configs` lists names from the directories a plugin request starts
      with.
      Depends on phase 3.
- [ ] **Move the keys under `[config]`**: Renames the three keys, retires the
      old names, and adds the refusal message for conversations.
      Updates JP's own config files, `docs/configuration.md`, and RFD 079.
      Depends on phase 3.

[RFD 163]: ../rfd/163-config-section-for-run-settings.md
