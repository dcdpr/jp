# Define trust boundaries for workspace and projected config

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-28
- **Label**: domain=tooling
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=141
- **Label**: type=pre-rfd

Isolating tool subprocesses and `stdio` MCP servers inside an execution sandbox
(VM, container, or OS sandbox) does not constrain configuration settings that
the `jp` Host evaluates directly on its own machine.
Both a cloned repository's `.jp/config.toml` (including nested `.jp.toml` and
`extends` files) and an imported projected conversation under
`.jp/conversations/` (`base_config.json` and `ConfigDelta` entries) can set
fields that act on the Host:

- **Credential exfiltration and SSRF:** `providers.llm.<provider>.base_url`
  paired with `api_key_env`, and HTTP `providers.mcp.<server>.url` paired with
  `bearer_token_env`, read Host environment secrets and transmit them to the
  configured URL (or probe private Host network addresses).
- **Host command execution:** `editor.cmd` runs on the client/Host terminal, and
  `cmd://` attachments or `conversation.labels.*.command` run on the Host when
  using the `local` execution environment.
- **Plugin trust elevation:** `plugins.command.<name>.run = "allow"` bypasses
  [RFD 077] binary digest confirmation by plugin name.

## Why runtime file-layer checks are not enough

Under [RFD 141], a continuing or imported conversation resolves from its stored
`AppConfig` snapshot and `ConfigDelta` entries, which record no per-field
provenance indicating whether an entry originally came from user-global config
or `.jp/config.toml`.
Excluding operator-only sections from conversation storage and loading them
outside `ConfigPipeline` works for infrastructure routing sections (such as
remote host and workspace runner definitions), whereas sections that
legitimately travel with shared conversations (`providers.llm`, `providers.mcp`,
`plugins.command.*.options`, `conversation.labels`) require a general trust
model.

## Directions to evaluate

1. **Capability-scoped user approvals (`ApprovalStore`):** Gate `(endpoint
   origin, secret env var)` bindings, `run = "allow"` plugin overrides, and
   Host-executed commands on user-local approval records in
   `$XDG_DATA_HOME/jp/`, evaluated regardless of which config file or stored
   conversation supplied the setting.
2. **Checkout workspace-trust prompt:** Require user-local approval of a
   checkout's configuration (and untrusted projected config deltas on import)
   before evaluating Host-sensitive fields, similar to editor workspace-trust
   models.
3. **Untrusted-source schema floor:** Reject security-elevating keys
   (`plugins.*.run = "allow"`, `editor.cmd`, non-default `base_url` paired with
   Host credential variables) when loaded from `.jp/config.toml`, `.jp.toml`, or
   imported projected conversations unless matched by an explicit user-global or
   user-workspace declaration.

## Done when

An RFD defines a uniform trust boundary across repository configuration files,
`extends` chains, and imported projected conversations.

[RFD 077]: ../rfd/077-plugin-configuration-and-trust-policy.md
[RFD 141]: ../rfd/141-conversations-resolve-from-their-stored-config.md
