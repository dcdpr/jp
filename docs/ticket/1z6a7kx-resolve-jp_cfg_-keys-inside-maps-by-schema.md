# Resolve `JP_CFG_*` keys inside maps by schema

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-07
- **Label**: domain=plugins
- **Label**: package=jp_config
- **Label**: package=jp_plugin
- **Label**: relevant-rfd=162
- **Label**: relevant-rfd=164
- **Label**: type=pre-rfd

An environment variable separates key segments with `_`, which also occurs
inside names.
Typed config sections are safe: each matches its own field names in full
(`kv.p("lock_wait")`, then `"timeout_secs"`), and
`every_key_is_assigned_the_same_from_the_environment_and_the_command_line`
checks every path `AppConfig::fields()` names.
Maps are not.
Once dispatch reaches a map, `KvAssignment::assign_to_entry` takes the entry
name with `trim_prefix_any`, which splits at the first `_`, and `fields()` names
each map only once, so the test never exercises a key inside a map.

Two cases, found reviewing #1430:

- **Map keys.** `JP_CFG_CONVERSATION_TOOLS_FS_READ_FILE_ENABLE=false` treats
  `fs` as the tool name and `read_file_enable` as a key under it, which fails as
  an unknown key (verified from the code, not run).
  MCP servers (`providers.mcp`) and model aliases go through the same path.
- **Free-form values.** `JsonValue::assign` nests whatever remains, so a
  provider parameter or plugin option named `foo_bar` silently becomes
  `foo.bar`.
  This is how `JP_CFG_ASSISTANT_MODEL_PARAMETERS_KEEP_ALIVE_SECS` used to end up
  as `other.keep.alive.secs`.

The raw-JSON form (`JP_CFG_...=:{"foo_bar": 1}`) keeps names whole and is the
workaround today.

RFD 162 decides the first case: an environment key is resolved to path segments
by the schema, and T-2cmtdsj builds it for typed maps.
This ticket keeps the second case, free-form values.

## Direction

- **Map keys split by the value type's schema.** The fields of the map's value
  type are known, so try each split point and keep the one where the remainder
  names a field (`fs_read_file` + `enable`).
  Two splits that both resolve are an error naming both, not a guess.
- **Every free-form map has an owner, and JP is the default owner.** JP's rule
  is flat keys: the whole remainder is one name, so `foo_bar` is the key
  `foo_bar`, never `foo.bar`.
- **An owner that declares a schema replaces JP's default.** A command plugin
  declares the schema of its `options` in its manifest; a provider can declare
  the parameters it reads.
  The env key is then matched against the paths that schema names, and a schema
  with ambiguous paths (`foo_bar` alongside `foo.bar`) is rejected where it is
  declared.
- **Failing loudly is the alternative to flat keys** for a map with no schema:
  reject an env key whose remainder still contains `_`, pointing at the raw-JSON
  form.
  Settle between the two in the RFD.

## Open question: load order

`jp_cli::load_base_partial` reads the config files and applies `JP_CFG_*`
(`jp_config::util::load_envs`) in one step, before any plugin is discovered, so
a schema from a plugin manifest is not known yet when the variables are parsed.
The second existing pass (the conversation layer and `--cfg`) is not the right
place either.
One shape: keep the raw assignments that land under `plugins.command.*.options`
and apply them again once the manifest is read.

## Compatibility

The flat default changes what an existing variable means:
`..._OPTIONS_MY_OPTION_FIELD` sets `my.option.field` today and `my_option_field`
afterwards, until the plugin declares a schema.
This breaking change is acceptable.

Related: T-0px2158 decides which keys stay in `assistant.model.parameters` at
all, which shrinks the free-form surface this has to cover.
