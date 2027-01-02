# Walk config files against the schema before deserializing

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=162
- **Label**: type=task
- **Parent**: T-2cmt3a8

Second of the four tasks of [RFD 162].

A config file, a file passed to `--cfg`, and the configuration block of a query
draft are parsed to a raw value, walked against the schema, and deserialized
from what is left.
An unknown key still fails the load, and [RFD 164] changes that.

- [ ] Parse each of the three sources to a raw value, and walk it before typed
      code reads it.
- [ ] Fail on unknown keys with an error that names every unknown key in the
      source, not only the first.
- [ ] Fail on a retired key with an error that names its replacement.
- [ ] Prune tables left empty after removing unknown keys, while preserving
      explicitly written `{}` tables.
      This holds for every source the walk reads, stored configs included.
- [ ] Deserialize a source that has no unknown keys from its text, so that a
      type error keeps its line and column.
- [ ] Keep config types strict in serde.

Depends on T-2cmtc5v, and can be built alongside T-2cmtdsj.
Phase 1 of [RFD 163] (T-2cmt8zq) needs this for the error on `loader.reset` in a
config file.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
[RFD 163]: ../rfd/163-config-section-for-run-settings.md
[RFD 164]: ../rfd/164-unknown-configuration-keys.md
