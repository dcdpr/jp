# Decide whether a plugin host's --cfg applies to its queries

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: relevant-rfd=038
- **Label**: relevant-rfd=072
- **Label**: relevant-rfd=163
- **Label**: relevant-rfd=164
- **Label**: type=question

A command plugin host started with `--cfg` arguments, such as `jp --cfg
assistant.model.id=openai/gpt-5 serve-chat` or `jp --cfg
config.unknown_fields.default=error serve-chat`, does not apply them to the
queries it starts on a plugin's behalf.

`crates/jp_cli/src/cmd/plugin/dispatch.rs` resolves configuration in three
places, and they disagree:

| Path                                              | Files and env | Host's invocation `--cfg` | Request's `cfg` |
| ------------------------------------------------- | ------------- | ------------------------- | --------------- |
| `read_config` with `reload` (`reload_config`)     | yes           | yes                       | n/a             |
| A new conversation (`new_conversation_config`)    | yes           | no                        | yes             |
| A continuing conversation (`conversation_config`) | yes           | no                        | yes             |

So a plugin that reads the configuration back sees the host's flags, while the
queries it starts do not.
For `config.unknown_fields`, this means a host started with `--cfg
config.unknown_fields.default=error` reports an unknown key in a request's `cfg`
as a notice instead of rejecting it (PR #1462 review).

## Options

- **Apply the host's `--cfg` under each request's `cfg`, for every setting.**
  The queries then match `read_config` and `jp query`.
  The host's reset keywords come along: a host started with `--cfg WORKSPACE`
  would drop the conversation layer of every conversation it continues, and
  `--cfg NONE` would start each query from program defaults.
  Those would need either a defined meaning here or to be refused for a plugin
  host.
- **Apply only the host's `[config]` section.** The policy then holds without
  changing which model or other values a query runs with.
  It makes `[config]` behave differently from every other setting on this path.
- **Keep the current behavior, and document it.** A plugin chooses the
  configuration of the queries it starts; the host's flags configure only the
  host.
  `reload_config` would then arguably drop the invocation flags too, so a plugin
  reads what its queries run with.

## Done when

The three paths follow one rule, it is documented where `config.unknown_fields`
and plugin hosts are described, and a test pins it for a new and a continuing
conversation.
