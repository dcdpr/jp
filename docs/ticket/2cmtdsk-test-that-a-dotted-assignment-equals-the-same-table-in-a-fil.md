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
path defined in the schema.

- [ ] Add the law test beside the existing law tests in
      `crates/jp_config/src/delta/law_tests.rs`.
      It covers every path defined in the schema, including a key inside a map
      entry and both forms of a setting that takes a short form or a table,
      written as a file table, a dotted `--cfg` key, and a `JP_CFG_*` variable.
- [ ] List each allowed exception beside the test under one of the two
      categories in RFD 162: file-scoped keys (such as `extends`) and operations
      config files cannot express (`key:=null`, `list.0.field=v`).
- [ ] Add a test enumerating ambiguous unions from the schema so adding one is
      caught in review.
- [ ] File or fix each difference outside those two categories.
      T-239zx0a lists the ones known for settings that take a short form or a
      table.

Depends on T-2cmtdsh and T-2cmtdsj.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
