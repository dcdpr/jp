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

JP holds the configuration keys it knows to `config.unknown_fields` (T-1j1mmpq):
a key no field accepts is an error, a notice on stderr, or ignored, by `default`
and by per-path `overrides`.
A command plugin's `plugins.command.<name>.options` table is outside that check.
JP's schema describes it as a map of unknown values, hands it to the plugin in
`init.options`, and never looks inside.

What becomes of a misspelled option is therefore up to each plugin, and today
that is:

- **Any option key a plugin does not read is dropped without a word.**
  `plugins.command.ticket.options.dri = "x"` produces no error, notice, or log
  line.
  All six plugins with options read them through serde and ignore unknown keys:
  `jp-ticket`, `jp-wiki`, `jp-rfd`, `jp-review`, `jp-vite`, and `jp-serve-chat`.
- **Label vocabularies are the one exception, and a partial one.** `jp ticket`,
  `jp wiki`, and `jp rfd` apply `default` and `overrides` to the fields of a
  `labels` entry they do not read, through `doc::unknown::UnknownFields`.
  That path differs from the host's check in five ways:
  - It logs nothing, where the host logs every unknown key at `warn`.
  - It cannot name the file that wrote the key, because a plugin receives the
    merged configuration.
  - It covers commands only.
    A tool call reads the vocabulary as declared and is not held to the
    settings: the host ignores what a plugin prints during a tool call (RFD
    072), so all a call can say is its outcome, which the assistant reads, and a
    configuration problem is the user's to act on.
  - It reimplements the override precedence rule of `jp_config::unknown`, and
    only tests on each side keep the two in step.
  - It has no equivalent of the paths JP rejects by default.

## Proposal

A plugin declares a JSON Schema for its options, and the host checks
`plugins.command.<name>.options` against it the way it checks every other key:
the same `default` and `overrides`, the same notice naming its source, the same
`warn` log line, and the same once-per-run printing in a host that stays up.

The check runs before the plugin does, and never during a tool call:

- when `jp <plugin>` is dispatched, before the plugin is started;
- when a turn admits the plugins its tools run through (`admit_turn_plugins`),
  before the first request to the provider.

A notice is printed once on stderr, and under `error` the command or the query
stops there.
Nothing about a plugin's options reaches the assistant, as a tool result or as
a failed call.

The plugin stops deciding anything about unknown keys.
`doc::unknown` and the vocabulary warnings in `jp-ticket`, `jp-wiki`, and
`jp-rfd` are deleted.
`jp ticket check` and `jp wiki check` keep reporting vocabulary fields whatever
the settings say.
A plugin that reads another plugin's options has nothing to check either: `jp
rfd` reads the ticket vocabulary, and `jp wiki` reads the RFD and ticket
directories.

A plugin that declares no schema keeps its options opaque, as they are today.

## Not doing

A plugin-to-host notice message, with which a plugin would report an option it
does not read for JP to print, was considered as a bridge until the schema
exists, and dropped:

- A command already prints through JP's printer, so the message would add only
  the `warn` log line and JP's wording.
- In a tool call it arrives once the turn is under way.
  A notice would print in the middle of the turn's output, and `error` has
  nothing acceptable to do: the model has asked for the tool, so the call has to
  be answered with something.
- The schema makes it redundant, since JP then finds the unknown keys itself,
  and a protocol message is hard to remove afterwards.

## To design

- **Where the schema is declared.** The manifest is read from the binary without
  running it (`jp_plugin::manifest`), which discovery already does for every
  plugin it finds, so checking before the plugin runs costs no extra process.
  It is also available for a plugin the run policy denies or has not approved,
  but it is capped at 64 KiB.
  The `describe` answer has no cap, but it means running each plugin once
  before every turn, and admission precedes every spawn (RFD 072), so a plugin
  that may not run would have its options left unchecked.
- **How the schema reaches the check.** A config file is walked against the
  static `AppConfig` schema while it loads (`jp_config::util`), which is what
  lets a notice name the file.
  Either a plugin's schema is spliced in at `plugins.command.<name>.options`
  before that walk, or the raw `options` tables are kept with their sources and
  checked once the schema is known.
  `--cfg` and `JP_CFG_*` assignments into `options` need the same answer.
- **Which JSON Schema.** `jp_config::strip` walks a `schematic::Schema`.
  Decide the subset a plugin may use (objects, maps, arrays, unions,
  references), and whether it is converted to that type or walked directly.
  A label vocabulary is a map of entries, so the values of a map have to be
  describable.
- **Error by default.** Whether a plugin can mark a table as rejecting unknown
  keys, as `#[config(schema_deny_unknown_fields)]` does for JP's own types.
  `additionalProperties: false` is the natural spelling.
- **Values.** Whether the host also reports a value of the wrong type, or leaves
  values to the plugin.
- **Version skew.** The schema comes from the installed binary, so a key is
  unknown when that binary does not read it.
  This is the wanted reading for an option written for a newer plugin, and
  `overrides` is how a shared configuration carries one.
- **Tool options.** `conversation.tools.<name>.options` is opaque in the same
  way, for the tools a plugin serves and for local tools (T-04kss8j).
  Decide whether one mechanism covers both.
- **Compatibility.** A host ignores a manifest key it does not know, so the
  declaration can be added without a new manifest version.

Related: T-1j1mmpq (the check this extends), T-04kss8j (the same gap in
`jp-tools`), T-229vp8c (how a plugin's failed tool call is reported today), RFD
072 (command plugins and the manifest), RFD 077 (plugin configuration).
