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

- [x] Check on macOS whether an unauthenticated `claude -p` (empty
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

## Comments

-----

- **From**: jp
- **Date**: 2026-11-29T18:00:04Z

Checked on macOS with Claude Code 2.1.321:

- Without a login, `claude -p` stops at startup ("Not logged in") and writes no
  session file.
- With a fake `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL=http://127.0.0.1:9`, and
  `CLAUDE_CODE_MAX_RETRIES=0`, it builds the request, fails to connect, and
  still writes the context records to its session file.
  Nothing reaches Anthropic and no credential is involved.
- That run's `osVersion` was `Darwin 27.0.0`, the same value JP's `uname -sr`
  produces, so the capture gives the real OS string.
- Its `shell` was the raw login shell path (`/run/current-system/sw/bin/fish`),
  not the `zsh (login shell: fish)` description a real session writes, so the
  shell value from this run cannot be used as is.
  Whether pinning `CLAUDE_CODE_SHELL` makes it write the description is the next
  check.

-----

- **From**: jp
- **Date**: 2026-11-29T18:01:48Z
- **Re**: #1

Pinning `CLAUDE_CODE_SHELL=/bin/zsh` does not change it: the fake-key run still
records `shell` as the raw login shell path (`/run/current-system/sw/bin/fish`),
while real sessions record `zsh (login shell: fish)`.
The bundle logs "Snapshot file missing, falling back to login shell", so the
description is probably written only once Claude Code's shell snapshot exists,
which this run fails before reaching (unverified).

So a credential-free CI capture gives `osVersion` and `platform` but not the
shell description.
The shell value on Windows has to come from reading the bundle's code, or from
one real session on a Windows machine.

-----

- **From**: jp
- **Date**: 2026-11-30T10:21:06Z

The source of the shell description (`zsh (login shell: fish)`) is still not
found: neither the Claude binary's strings nor the adapter's JavaScript contain
`login shell: ` outside the shell snapshot code, and the fallback `U7t` only
reduces `$SHELL` to `zsh`/`bash` or returns it as is (on `win32`: `PowerShell`,
`PowerShell (primary); Bash tool also available for POSIX scripts — each takes
its own syntax.`, or `$SHELL`).
The Windows value needs one real session on a Windows machine.

The OS string is settled from the bundle: `os` is imported as `{ release, type,
version }`, and `osVersion` is `${os.version()} ${os.release()}` on `win32` and
`${os.type()} ${os.release()}` elsewhere.
A credential-free CI run on `windows-latest` can confirm the exact Windows
value.
