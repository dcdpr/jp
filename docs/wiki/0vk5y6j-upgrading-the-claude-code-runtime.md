# Upgrading the Claude Code runtime

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-22
- **Parent**: W-00pe50b
- **Label**: domain=llm
- **Label**: relevant-rfd=110
- **Summary**: The commands for moving the Anthropic subscription route to a new
  claude-agent-acp and Claude Code release: installing it, updating JP,
  re-recording the fixtures, and the checks a recording cannot make.

JP sends Anthropic subscription requests through Claude Code, by way of the
`claude-agent-acp` adapter.
The release pair JP is tested against is `ADAPTER_VERSION` and `CLAUDE_VERSION`
in `crates/jp_llm/src/provider/anthropic/acp.rs`.
Any other pair still runs, with a `WARN` at the start of each turn, but running
tests with `RECORD=1` refuses it.
W-00dxybe explains what the recorded tests measure; this page is the procedure.

The commands are for fish and run from the repository root.
Two variables are used throughout: the credential store path and the login
directory for the recorded tests (the registered subscription whose name sorts
first).

```fish
set creds "$HOME/Library/Application Support/jp/credentials.json"   # ~/.local/share/jp/credentials.json on Linux
set login (jq -r '[.credentials.llm.anthropic | to_entries[] | select(.value.directory != null)] | min_by(.key) | .value.directory' $creds)
```

## 1. Find a release

```fish
set acp (npm view @agentclientprotocol/claude-agent-acp version)
set sdk (npm view @agentclientprotocol/claude-agent-acp@$acp dependencies --json | jq -r '.["@anthropic-ai/claude-agent-sdk"]')
npm view @anthropic-ai/claude-agent-sdk@$sdk claudeCodeVersion
```

The last line is the Claude Code release that the adapter bundles.
When no published adapter bundles the Claude Code version you need, build an
unreleased one from source, as step 2 shows.

## 2. Install

Install into the npm prefix of the copy that is first on `PATH`.
A plain `npm install --global` installs into npm's default prefix, which an
earlier install elsewhere on `PATH` can shadow.

```fish
set prefix (path dirname (path dirname (type -p claude-agent-acp)))
```

A published release:

```fish
npm install --global --prefix $prefix @agentclientprotocol/claude-agent-acp@$acp
```

An unreleased build, from a checkout of the revision to build:

```fish
npm ci && npm run build && npm pack
npm install --global --prefix $prefix ./agentclientprotocol-claude-agent-acp-*.tgz
```

A source build reports the adapter version from `package.json`, which may match
a published release; only the Claude Code version distinguishes them.

Check the result:

```fish
type -a claude-agent-acp
claude-agent-acp --version; claude-agent-acp --cli --version
```

`type -a` lists every copy on `PATH`; the versions come from the first.

## 3. Update JP

- Update `ADAPTER_VERSION` and `CLAUDE_VERSION` in
  `crates/jp_llm/src/provider/anthropic/acp.rs`, and the version tests in
  `crates/jp_llm/src/provider/anthropic/acp/tests.rs`.
- Update the versions and install command in `docs/help/claude-agent-acp.md` and
  `docs/README/providers.md`, and the pair at the top of W-00dxybe.
- Add any new model to `KNOWLEDGE_CUTOFFS` in
  `crates/jp_llm/src/provider/anthropic/acp/context.rs`, using the cutoff from
  step 7.

Until the change merges, run queries with `just run q ...`.
An installed `jp` built from an earlier `main` checks against the earlier pair,
and a conversation that `just run` saved may not load in it.

## 4. Re-record

Recording sends real requests and spends subscription allowance.
Turn off paid Usage credits in Claude's Settings > Usage first if no overage is
permitted.

```fish
RECORD=1 just test -p jp_llm -j1 --no-fail-fast provider::anthropic::acp:: provider::tests::anthropic_subscription::
cargo insta accept
just test -p jp_llm
```

Each recording first checks that the installed pair is the one in `acp.rs` and
that the login is signed in.
A test that fails while recording still overwrites its cassette.
Record it again on its own before committing:

```fish
RECORD=1 just test -p jp_llm <test name>
```

## 5. Prompt cache across turns

`a_follow_up_turn_reads_the_previous_turn_from_cache` fails when the second turn
reads nothing from the cache that the first turn wrote.
That means the second request differs from the first somewhere before the first
request's cache breakpoint.
If the test passes, the check is complete; use the commands below to diagnose a
failure.
In a passing run, the second turn's `cache_read_input_tokens` equals the first
turn's `cache_creation_input_tokens` (or one less).

Claude Code saves no session for a conversation's first turn, so only the second
turn's session file exists.
It holds the context records JP wrote and the request Claude Code built from
them.

```fish
RECORD=1 JP_DEBUG=1 just test -p jp_llm a_follow_up_turn_reads_the_previous_turn_from_cache --no-capture 2>&1 | tee /tmp/cross_turn.log
set id (string match -rg '"turn":2,"usage":\{"native_session_id":"([^"]+)"' < /tmp/cross_turn.log)
set t2 $login/projects/*/$id.jsonl
```

Inspect the messages of the second request, showing each message's role and
whether it carries a cache breakpoint.
The breakpoint sits on the last message.
A system message after the newest prompt means Claude Code appended a change
record, which the next command inspects:

```fish
jq -s '(map(select(.type == "api-request-blob")) | map({(.hash): .message.role}) | add) as $role
  | map(select(.type == "api-request"))[0] as $request
  | [$request.tail | to_entries[] | .key as $i
     | {i: $i, role: $role[.value], marked: any($request.cacheControl[]; .path[0:2] == ["messages", $i])}]' $t2
```

Compare the context records JP wrote against those Claude Code writes in a
native session.
They must match record for record, apart from machine- and model-specific values
and these two differences:

- JP's `session_context` is empty, because JP turns Claude Code's git
  instructions off.
- `hasNoTools` appears only in a session without tools, such as the test's.

No record in JP's session may carry a `changes` field:

```fish
claude-agent-acp --cli --model claude-sonnet-5-5 -p "Reply with ok."
set native (ls -t ~/.claude/projects/*/*.jsonl | head -1)
jq -c 'select(.type == "attachment") | .attachment | select(.type | IN("environment", "model", "session_context", "date", "credential_org"))' $native
jq -c 'select(.type == "attachment") | .attachment' $t2
```

The native session uses Claude Code's default login in `~/.claude`.

## 6. Silent-turn reminder

JP turns the reminder off with `CLAUDE_CODE_SILENT_TURN_REMINDER=0`, which is
undocumented and can stop working in a new release.
The recorded tests run without tools, so they never trigger it.

First check that Claude Code still sends it on its own:

```fish
claude-agent-acp --cli -p "Read Cargo.toml, justfile, README.md, deny.toml, bacon.toml, .clippy.toml and .rustfmt.toml, one tool call per step and no text between the calls. Then reply with each file's line count."
grep -c silent_turn_reminder (ls -t ~/.claude/projects/*/*.jsonl | head -1)
```

A count of 0 makes the check inconclusive; stop there.

Then check that JP suppresses it.
The task runs as the second turn of a conversation, because Claude Code saves no
session for a first turn.
Set `name` to a login listed by `jp provider llm auth list`:

```fish
set name sub
set dir (jq -r --arg name $name '.credentials.llm.anthropic[$name].directory' $creds)
JP_DEBUG=1 just run q --auth sub:$name -n -E "Reply with ok."
JP_DEBUG=1 just run q --auth sub:$name -E -t fs_read_file "Read Cargo.toml, justfile, README.md, deny.toml, bacon.toml, .clippy.toml and .rustfmt.toml, one tool call per step and no text between the calls. Then reply with each file's line count."
grep -c silent_turn_reminder (ls -t $dir/projects/*/*.jsonl | head -1)
```

The count must be 0.

## 7. Knowledge cutoffs

Claude Code writes a `model` record naming the model's knowledge cutoff, and JP
writes the same record when it rebuilds a conversation.
Read the cutoff Claude Code uses for a model:

```fish
claude-agent-acp --cli --model claude-opus-5-6 -p "Reply with ok."
jq -c 'select(.type == "attachment") | .attachment | select(.type == "model")' (ls -t ~/.claude/projects/*/*.jsonl | head -1)
```

Copy `identity.knowledgeCutoff` into `KNOWLEDGE_CUTOFFS`.
