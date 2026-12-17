# `config set` with `+=` overwrites a list in a config file

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: type=bug

`jp config set providers.mcp.x.arguments+=--verbose` writing to a config file
replaces the file's existing list instead of extending it.
`config set` builds its values on an empty partial, so the partial holds only
the appended elements, and `ConfigFile::merge_delta`
(`crates/jp_config/src/fs.rs`) writes that value over the file's key:
`deep_merge_toml` only recurses into tables, and inserts anything else whole.

A file holding `arguments = ["mcp"]` therefore ends up with only the new
elements.
This applies to every list field, whatever its default merge strategy.
Since T-23q7frx the written value is `{ value = ["--verbose"], strategy =
"append" }`, which still drops the file's own `["mcp"]`.

`+=` against a file should extend the list the file already holds (or, when the
file holds none, write the appending wrapper so it extends lower layers).
