# Say where a conversation's missing config entry comes from

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: relevant-rfd=141
- **Label**: type=enhancement

Phase 2 of [RFD 141].
Depends on T-26tkx5h.

Once config files stop filling gaps in an existing conversation, the user must
import any missing entry explicitly.
Errors and documentation must explain this.

- [ ] Update the errors for unknown `--tool` names, unknown model aliases, tool
      entries missing `source`, and plugin checksum mismatches to state whether
      the entry is missing or pinned in the conversation's config, and to name
      the `--cfg` directive that updates it.
- [ ] Update `docs/configuration.md` (Conversation Configuration), step 12 of
      [RFD 079], and the "Conversations Pin Their Config" section of
      `.jp/config/knowledge/jp-config.toml` to reflect the new rule.

[RFD 079]: ../rfd/079-config-sources-and-load-order.md
[RFD 141]: ../rfd/141-conversations-resolve-from-their-stored-config.md
