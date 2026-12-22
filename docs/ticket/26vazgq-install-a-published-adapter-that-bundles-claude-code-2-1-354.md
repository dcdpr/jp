# Install a published adapter that bundles Claude Code 2.1.354

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=follow-up

JP is tested against `claude-agent-acp` 0.119.0 with Claude Code 2.1.354, the
first Claude Code that serves Claude Opus 5.6.
No published adapter bundles that pair: upstream 0.119.0 ships Claude Code
2.1.353, and the update is agentclientprotocol/claude-agent-acp#1892.
Until a release includes it, the install instructions tell users to build the
adapter from that pull request, and the install hint JP prints names a release
that triggers the unsupported-version warning.

Once upstream publishes a release with Claude Code 2.1.354 or later, follow
W-0vk5y6j to move to it.

- [ ] Pin `ADAPTER_VERSION` and `CLAUDE_VERSION` in `acp.rs` to the published
      release.
- [ ] Drop the build-from-pull-request steps in `docs/help/claude-agent-acp.md`,
      `docs/README/providers.md`, and W-00dxybe.
- [ ] Re-record the ACP fixtures against the published release.
