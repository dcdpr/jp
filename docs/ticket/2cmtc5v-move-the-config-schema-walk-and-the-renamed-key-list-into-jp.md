# Move the config schema walk and the renamed-key list into jp_config

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: package=jp_config
- **Label**: package=jp_conversation
- **Label**: relevant-rfd=162
- **Label**: type=task
- **Parent**: T-2cmt3a8

First of the four tasks of [RFD 162].

`jp_conversation::compat` walks a stored conversation config against the
`AppConfig` schema and removes the keys the schema does not name.
RFD 162 makes that walk the one detector of unknown keys for every config
source, so it moves to `jp_config`, where the file loader and key-value
assignment can use it.
The list of renamed keys (`RENAMED_KEYS`) moves with it and becomes the list of
retired keys.

- [ ] Move the walk (`strip_unknown_fields` and its helpers) into `jp_config`,
      taking any schema.
- [ ] Move `RENAMED_KEYS` into `jp_config` as the list of retired keys.
      Each entry names the old path and what replaces it: the path the key moved
      to, or what to do now that the key is gone.
- [ ] Classify each key as known, retired, or unknown during the walk.
      Any path defined in the schema is known, even if the retired list also
      contains it.
- [ ] Read stored configs in `jp_conversation::compat` through both.
      A retired key is moved to its new path, or dropped when the stored config
      has no place for it.

This changes no behavior and can be merged on its own.
T-2cmtdsh and T-2cmtdsj depend on it.

The branch of PR #1462 has a version of the moved walk to start from, in
`crates/jp_config/src/strip.rs`.
It also checks the keys beside a `{ value, strategy }` wrapper on a flattened
map, which the walk in `jp_conversation::compat` skips.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
