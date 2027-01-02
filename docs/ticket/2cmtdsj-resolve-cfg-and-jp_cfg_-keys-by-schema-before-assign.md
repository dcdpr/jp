# Resolve --cfg and JP_CFG_* keys by schema before assign

- **Status**: Todo
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2027-01-02
- **Label**: package=jp_config
- **Label**: relevant-rfd=162
- **Label**: type=task
- **Parent**: T-2cmt3a8

Third of the four tasks of [RFD 162].

A dotted `--cfg` key and the name of a `JP_CFG_*` variable are resolved to path
segments against the schema, once, before `assign` runs.
`assign` then receives only keys the schema names.

- [ ] Resolve a dotted key and a variable name to path segments by the schema.
- [ ] Split a variable name inside a typed map by the fields of the map value
      type: `JP_CFG_CONVERSATION_TOOLS_FS_READ_FILE_ENABLE` is the tool
      `fs_read_file` and the field `enable`.
      Fail when a name has two readings, and name both.
      This is the typed-map half of T-1z6a7kx.
- [ ] Resolve an environment variable name to a known path when one exists, even
      if another segmentation matches a retired key.
- [ ] Walk a JSON `--cfg` object, and a JSON value assigned to a key, with the
      walk a config file goes through.
- [ ] Fail before `assign` runs on any key not in the schema, and fail on
      retired keys with their replacement.
      Remove `moved_key` and the match arm kept for
      `plugins.shutdown_timeout_secs`.
- [ ] Keep an `assign` arm that matches nothing an error.
      For a key that belongs to another form of the value, such as `url`
      assigned to an MCP server that uses the stdio transport, the error names
      the mismatch.
- [ ] Switch a short form to its table when a field is assigned onto it, so that
      `--cfg conversation.labels.stage.run=allow` over `stage = "review"` gives
      the configuration the file table gives.
      T-239zx0a decides whether the value of the short form is kept.
- [ ] Extend
      `every_key_is_assigned_the_same_from_the_environment_and_the_command_line`
      to keys inside map entries.

Depends on T-2cmtc5v, and can be built alongside T-2cmtdsh.
Phase 2 of [RFD 163] (T-2cmt8zq) edits the same root `assign` arms and is
smaller, so it lands first.

This is the largest of the four tasks, and RFD 162 names resolving environment
keys by schema as its riskiest change.

[RFD 162]: ../rfd/162-config-keys-are-decided-by-the-schema.md
[RFD 163]: ../rfd/163-config-section-for-run-settings.md
