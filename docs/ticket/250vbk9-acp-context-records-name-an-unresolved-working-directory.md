# ACP context records name an unresolved working directory

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: client=cli
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_cli
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=bug

On the ACP subscription route, JP writes the `environment` context record with
`QueryContext::root` as its working directory (`gather` in `acp/context.rs`).
Claude Code reports its working directory with symlinks resolved.
When the two differ, Claude Code treats the directory as changed.
On every resumed session it adds an `environment` record with `changes` to the
newest prompt, and the model receives:

```text
# Environment update
 - Primary working directory: /private/tmp/jp-agent-recording (was /tmp/jp-agent-recording)
```

Observed on 2026-12-18 with Claude Code 2.1.321, on the second turn of a
conversation run from `agent_root()` on macOS, where `/tmp` is a symlink to
`/private/tmp`.

JP rebuilds the transcript from the conversation on the next request, without
that block.
The prompt the block was added to then differs from what Claude Code sent.
The turn after it should read the cache only up to that prompt, and the
reasoning of the reply to that prompt should fail Anthropic's prefix check.
Neither effect was measured: the conversation was too short to cache, and its
replies held no thinking.

## Where the paths differ

- **The recorded provider suite on macOS.** `agent_root()`
  (`lib/test_support.rs`) returns `/tmp/jp-agent-recording`.
  `anthropic_subscription::test_multi_turn_conversation` resumes a transcript
  that holds JP's context records, so its later turns were recorded with the
  block.
  The cassette does not show it: it holds the traffic between JP and the
  adapter, not the model request (T-1zkg6gn).
- **A workspace selected by path.** `jp -w <path>` joins the path to the launch
  directory and uses the result as written (`cmd/workspace/target.rs`,
  `Workspace::find_root`).
  A path through a symlink, or one that holds `..`, then reaches
  `QueryContext::root` unresolved.
  Read from the code, not run.

A root found from the launch directory comes from `getcwd`, and a root from the
registry is resolved when it is registered (`upsert_root`), so those two match
what Claude Code reports.
A session's active workspace is the root that was selected (`record_selection`),
so it keeps the spelling of a `-w <path>` selection.

## Fix

Resolve the path where it enters, so that every workspace root is canonical:

- `jp -w <path>` canonicalizes the joined path before it looks for the workspace
  root.
  The launch directory and the registry give canonical roots already, and a
  session records the resolved root from then on.
  `same_dir` in `bootstrap.rs` exists to compare two spellings of one checkout.
- `agent_root()` returns the canonical path of its directory.

Resolving before `Workspace::find_root` changes two more things:

- `find_root` walks up by removing the last component, so for `sub/..` it
  returns `sub/..` as the root, or goes on to look in `sub`.
  A resolved path has no `..`.
- A path that does not exist is refused.
  `find_root` walks up from such a path to the nearest workspace.

On Windows `canonicalize` returns a verbatim path (`\\?\C:\...`).
The registry stores its roots that way already, so `-w <path>` and `-w <id>`
then agree.
Whether a verbatim path is what Claude Code reports there is not checked, and JP
writes no context records on Windows yet (T-1trdd0j).

## Done when

- [ ] `jp -w <path>` selects the canonical root for a path through a symlink,
      pinned by a Unix-only test in `target_tests.rs`.
- [ ] `jp -w <path>` refuses a path that does not exist with the "No workspace
      found" error.
- [ ] `agent_root()` returns a canonical path.
