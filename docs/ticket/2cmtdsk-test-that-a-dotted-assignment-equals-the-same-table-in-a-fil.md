# Test that a dotted assignment equals the same table in a file

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: package=jp_config
- **Label**: relevant-rfd=162
- **Label**: type=task
- **Parent**: T-2cmt3a8

Last of the four tasks of [RFD 162].

RFD 162 requires a dotted assignment (`--cfg a.b.c=v` or `JP_CFG_A_B_C=v`) to
resolve to the same configuration as the same table in a config file, for every
path the schema names.

- [ ] Add the law test beside the existing law tests in
      `crates/jp_config/src/delta/law_tests.rs`.
      It covers every path the schema names, including a key inside a map entry
      and both forms of a setting that takes a short form or a table, written as
      a file table, a dotted `--cfg` key, and a `JP_CFG_*` variable.
- [ ] List each allowed difference beside the test, under one of the two kinds
      RFD 162 allows: a key that describes the config file declaring it, such as
      `extends`, and an operation a file cannot state (`key:=null` and
      `list.0.field=v`).
- [ ] Add a test that lists, from the schema, the unions the walk cannot tell
      apart, so that adding one is a visible change.
- [ ] File or fix each difference the test finds outside the two kinds.
      T-239zx0a lists the ones known for settings that take a short form or a
      table.

Depends on T-2cmtdsh and T-2cmtdsj.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
