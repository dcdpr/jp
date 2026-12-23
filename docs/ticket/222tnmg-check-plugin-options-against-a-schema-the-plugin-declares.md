# Check plugin options against a schema the plugin declares

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-13
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_plugin
- **Label**: relevant-rfd=072
- **Label**: relevant-rfd=077
- **Label**: type=pre-rfd

JP evaluates its own configuration keys against `config.unknown_fields`
(T-1j1mmpq): unrecognized keys are rejected, reported on stderr, or ignored
according to `default` and per-path `overrides`.
A command plugin's `plugins.command.<name>.options` table sits outside that
check.
JP's schema models it as a map of unknown values, passes it to the plugin in
`init.options`, and does not inspect it.

Each plugin currently handles misspelled options on its own:

- **Unrecognized option keys are dropped silently.**
  `plugins.command.ticket.options.dri = "x"` produces no error, notice, or log
  line.
  All six plugins with options deserialize them through serde and ignore unknown
  keys (`jp-ticket`, `jp-wiki`, `jp-rfd`, `jp-review`, `jp-vite`, and
  `jp-serve-chat`).
- **Label vocabularies are checked partially on the plugin side.** `jp ticket`,
  `jp wiki`, and `jp rfd` apply `default` and `overrides` to unrecognized
  `labels` entry fields via `doc::unknown::UnknownFields`.
  This differs from the host's check in five ways:
  - It emits no `warn` log lines.
  - It cannot name the source file because the plugin receives only the merged
    configuration.
  - It covers CLI commands only.
    Tool calls ignore `config.unknown_fields` because the host ignores plugin
    output during tool calls (RFD 072): only the tool outcome reaches the
    assistant, and configuration errors are for the user to fix.
  - It duplicates the override precedence logic from `jp_config::unknown`.
  - It has no equivalent to JP's default-rejection paths.

## Proposal

A plugin declares a JSON Schema for its options, and the host checks
`plugins.command.<name>.options` against it using the same `default`,
`overrides`, source-annotated stderr notices, `warn` logs, and per-process
deduplication used for JP's own configuration keys.

The check runs before the plugin executes, and never during a tool call:

- when `jp <plugin>` is dispatched, before the plugin starts;
- when a turn admits the plugins its tools depend on (`admit_turn_plugins`),
  before the first request to the provider.

Notices print once on stderr, and `error` stops the command or query before the
plugin runs.
Plugin option errors never reach the assistant as tool results or failed tool
calls.

Plugins stop checking unknown keys themselves.
`doc::unknown` and the vocabulary warning code in `jp-ticket`, `jp-wiki`, and
`jp-rfd` are removed.
`jp ticket check` and `jp wiki check` continue reporting unrecognized vocabulary
fields regardless of `config.unknown_fields`.
Plugins that read another plugin's options (`jp rfd` reading the ticket
vocabulary, `jp wiki` reading the RFD and ticket directories) no longer need to
validate them either.

Plugins that declare no schema keep their options opaque.

## Not doing

A plugin-to-host notice message for reporting unknown options was considered as
an interim bridge and rejected:

- CLI commands already print through JP's printer, so a protocol message would
  only add `warn` logging and consistent wording.
- During a tool call, the message arrives mid-turn: a notice would interleave
  with turn output, and `error` cannot cleanly abort a call the model has
  already requested.
- Once the host validates plugin schemas directly, the protocol message becomes
  redundant and difficult to remove.

## To design

### Where the schema is declared

The manifest is read from the binary without executing it
(`jp_plugin::manifest`), which discovery already does, so pre-launch validation
spawns no extra process and still covers plugins denied or unapproved by the run
policy.
However, the manifest is capped at 64 KiB.
The `describe` response has no size cap, but requires spawning each plugin
before every turn, and admission precedes spawning (RFD 072), leaving unapproved
plugins unchecked.

### How the schema reaches the check

Config files are walked against the static `AppConfig` schema during loading
(`jp_config::util`), which is how notices include source file paths.
Either plugin schemas are spliced into `plugins.command.<name>.options` before
that walk, or raw `options` tables are retained with their sources and checked
once plugin schemas are loaded.
`--cfg` and `JP_CFG_*` assignments into `options` need the same treatment.

### JSON Schema subset

`jp_config::strip` walks a `schematic::Schema`.
Decide which JSON Schema constructs a plugin may use (objects, maps, arrays,
unions, references) and whether to convert the schema to `schematic::Schema` or
walk JSON Schema directly.
Label vocabularies are maps of structured entries, so map value schemas must be
supported.

### Error by default

Decide whether a plugin can mark an object as rejecting unknown keys by default
(analogous to `#[config(schema_deny_unknown_fields)]`), using
`additionalProperties: false`.

### Value validation

Decide whether the host also reports type mismatches or leaves value validation
to the plugin.

### Version skew

The schema comes from the installed plugin binary, so a key is unknown if that
binary does not recognize it.
This matches how JP handles options from newer versions, with `overrides`
allowing shared configurations to stay compatible.

### Tool options

`conversation.tools.<name>.options` is opaque in the same way for both plugin
tools and local tools (T-04kss8j).
Decide whether one mechanism should cover both.

### Compatibility

Hosts ignore unknown manifest keys, so the schema declaration can be added
without bumping the manifest version.

Related: T-1j1mmpq (the check this extends), T-04kss8j (the same gap in
`jp-tools`), T-229vp8c (how failed plugin tool calls are currently reported),
RFD 072 (command plugins and the manifest), RFD 077 (plugin configuration).
