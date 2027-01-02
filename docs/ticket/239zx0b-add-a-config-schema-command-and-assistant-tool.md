# Add a config schema command and assistant tool

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: domain=tooling
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=060
- **Label**: type=feature

Answering questions about the configuration schema (which fields exist below a
path, what a field accepts, which fields take more than one form) means reading
many `jp_config` modules.
A schema query would answer them directly, for users and assistants.

## Proposal

- `jp config schema [PATH] [--depth N]` prints the schema at and below `PATH`:
  the shape of each field, the first line of its documentation, and its default,
  down to `N` levels (default 2).
  The data is `AppConfig::schema()`, which the schema walk of RFD 162 reads.
- `--shape union` (or similar) lists only fields that accept more than one form,
  with the shape of each form, such as a string or a table.
- A local `jp_config_schema(path, depth)` tool wraps the command, so an
  assistant can ask without reading source.
  Its default depth keeps the output small enough for a context window.

## Considerations

- Map keys and list items show as `*`, matching override paths in
  `config.unknown_fields` (RFD 164).
- A recursive type (tool parameters) is printed once and referred to by name
  below that.
- Output formats: text for the terminal, and the JSON schema fragment with
  `--format json`.
- Overlaps with RFD 060 (Config Explain), which explains values; this explains
  shape.
- Whether the tool in `.config/jp/tools` calls `jp` or depends on `jp_config`
  directly has not been checked.
