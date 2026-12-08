# jp config set formats added tables and arrays oddly

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: client=cli
- **Label**: package=jp_config
- **Label**: type=bug

`ConfigFile::merge_delta` (`jp_config::fs`) keeps the rest of the file as
written, but the keys it adds don't look like what a person would type:

- A new table is appended directly after the last line, with no blank line
  before its header:

  ```toml
  [conversation]
  start_local = false
  [providers.llm.anthropic]
  auth = ["subscription:default"]
  ```

- An array with more than one entry is written one entry per line, because the
  delta is serialized with `toml::to_string_pretty` before it is merged:

  ```toml
  auth = [
      "subscription:default",
      "api_key",
  ]
  ```

Reproduce with `jp config set --user-global --cfg
providers.llm.anthropic.auth=sub:default,api_key` against a file that already
has another table.
The tests `write_user_global_merges_into_the_existing_file` and
`write_user_global_creates_the_directory_and_file` in
`crates/jp_cli/src/cmd/config/set_tests.rs` pin the current output, and change
with the fix.

- [ ] Separate an appended table from the content before it with one blank line.
- [ ] Write short arrays inline, as `toml_edit` does by default.
- [ ] Leave existing tables and arrays exactly as written.
