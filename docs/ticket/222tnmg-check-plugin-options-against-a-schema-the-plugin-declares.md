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
- **Label**: relevant-rfd=164
- **Label**: type=pre-rfd

Under RFD 164, JP checks its own configuration keys against
`config.unknown_fields`: unrecognized keys are rejected, reported on stderr, or
ignored according to `default` and per-path `overrides`.
The `plugins.command.<name>.options` table of a command plugin sits outside that
check.
JP's schema models it as a map of unknown values, passes it to the plugin in
`init.options`, and does not inspect it.
A plugin receives no run setting (RFD 163), so it cannot apply
`config.unknown_fields` itself.

Under that RFD, each plugin handles misspelled options on its own:

- **Unrecognized option keys are dropped silently.**
  `plugins.command.ticket.options.dri = "x"` produces no error, notice, or log
  line.
  All six plugins with options deserialize them through serde and ignore unknown
  keys (`jp-ticket`, `jp-wiki`, `jp-rfd`, `jp-review`, `jp-vite`, and
  `jp-serve-chat`).
- **Label vocabularies skip and log.** `jp ticket`, `jp wiki`, and `jp rfd` skip
  an unrecognized field of a `labels` entry and log it, whatever
  `config.unknown_fields` says.
  `jp ticket check` and `jp wiki check` report those fields as problems.

As a result, with `default = "error"`, a misspelled option does not stop a
plugin command.
Only the `check` commands catch it, and only for vocabulary fields.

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

Plugins keep skipping and logging, as the fallback for a plugin that declares no
schema.
`jp ticket check` and `jp wiki check` continue reporting unrecognized vocabulary
fields regardless of `config.unknown_fields`.
A plugin that reads the options of another plugin (`jp rfd` reading the ticket
vocabulary, `jp wiki` reading the RFD and ticket directories) relies on the host
checking those options.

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

Sending `config.unknown_fields` to each plugin in `init`, for the plugin to
apply to its own options, was built in PR #1462 and dropped by RFD 164.
It put a second copy of the override precedence in the plugins, which cannot
name the file a field came from, and it sent a run setting out of the host.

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

Under RFD 162, config files are walked against the static `AppConfig` schema
while they load, which is how a notice can name the source file.
Either plugin schemas are spliced into `plugins.command.<name>.options` before
that walk, or raw `options` tables are retained with their sources and checked
once plugin schemas are loaded.
`--cfg` and `JP_CFG_*` assignments into `options` need the same treatment.

### JSON Schema subset

The schema walk (RFD 162) reads a `schematic::Schema`.
Decide which JSON Schema constructs a plugin may use (objects, maps, arrays,
unions, references) and whether to convert the schema to `schematic::Schema` or
walk JSON Schema directly.
Label vocabularies are maps of structured entries, so map value schemas must be
supported.

### Error by default

Decide whether a plugin can mark an object as rejecting unknown keys by default
(analogous to the schema marker behind JP's built-in `error` entries, RFD 164),
using `additionalProperties: false`.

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

Related: RFD 164 (the check this extends, and the skip-and-log stop-gap for
plugin options), T-1j1mmpq (the ticket behind that RFD), T-04kss8j (the same gap
in `jp-tools`), T-229vp8c (how failed plugin tool calls are currently reported),
RFD 072 (command plugins and the manifest), RFD 077 (plugin configuration).
