# Reuse the ACP prompt cache across turns on Windows

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-29
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=enhancement

On Windows, JP writes none of the five context records that let a follow-up ACP
turn read the earlier turns from the prompt cache (T-1s7kt7k).
`context::gather` returns `None` there because:

- `os_version()` has no Windows implementation, and the value Claude Code puts
  in `osVersion` on Windows is unknown (probably Node's `os.type()` and
  `os.release()`, such as `Windows_NT 10.0.26100`).
- `SHELL` is usually unset, and `claude_shell` follows Claude Code's Unix rule.
  On Windows Claude Code runs Git Bash (`CLAUDE_CODE_GIT_BASH_PATH`), and the
  shell description it writes is unknown.

Without the records, Claude Code appends its own after the newest prompt, so
every turn misses the cache across turns.
Caching within a turn works.

The only Windows machine available is the CI runner, which has no Claude login,
and a subscription token should not become a CI secret.
Both values are computed by Claude Code locally, so a capture may not need a
login.

- [ ] Check on macOS whether an unauthenticated `claude -p` (empty
      `CLAUDE_CONFIG_DIR`) writes the `environment` attachment record to its
      session file before the request fails.
- [ ] Read how the pinned Claude Code bundle builds `osVersion` and the shell
      description on `win32`; the JavaScript is the same on every platform.
- [ ] If the unauthenticated run writes the record, add a `workflow_dispatch`
      job on `windows-latest` that installs the pinned `claude-agent-acp`, runs
      it without a login, and prints the `environment` record.
- [ ] Implement `os_version` and the shell choice for Windows from those values,
      with unit tests pinning them.
- [ ] Update the provider guide, which says the records are written on macOS and
      Linux only.
