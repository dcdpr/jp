# Resolve existing conversations without filling from files

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=141
- **Label**: type=enhancement

Phase 1 of [RFD 141]: an existing conversation resolves its config from its
stored config, along with the `--cfg` directives and CLI flags of the
invocation.
Config files and environment variables no longer fill its gaps.

- [ ] Remove the fill from config files and environment variables, and the
      cleared-paths parameter, from `ConfigPipeline::partial_with_conversation`.
- [ ] Consolidate turn config resolution and delta recording into a single
      function that takes the conversation stream, the directive list, and the
      config loaded from files and environment, and call it from both `jp query`
      and `plugin::dispatch`.
- [ ] Invert the two per-key map fill tests
      (`a_workspace_label_reaches_an_existing_conversation` and
      `conversation_layer_keeps_a_server_only_the_file_layer_has`).
- [ ] Test that a tool defined only in config files, an unset optional field,
      and a `JP_CFG_*` environment variable do not reach an existing
      conversation; that a plugin `query` with `cfg = ["WORKSPACE"]` resets to
      the config loaded from files and environment; and that a persona enabling
      an undefined tool fails with an error naming the tool.

Can be reviewed and merged on its own.
Phase 2 of [RFD 142] depends on it.

[RFD 141]: ../rfd/141-conversations-resolve-from-their-stored-config.md
[RFD 142]: ../rfd/142-scoped-config-sources.md
