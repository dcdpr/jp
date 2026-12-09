# Claude Code adds its own context to every ACP request

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-19
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: type=bug

On the ACP subscription flow, Claude Code adds content to every model request
that JP did not write, even though JP passes a custom system prompt (`snapshot:
false`), `setting_sources: []`, and no built-in tools, and disables auto-memory
and hooks (`acp/options.rs`).

A retained transcript (`JP_DEBUG=1`) of a one-line query on `claude-agent-acp`
with Claude Code shows two additions in the `api-request-blob` records:

- An `# Environment` block: primary working directory, git worktree and `git
  stash` advice, platform, shell, OS version, advice about untrusted downloads,
  the model name and ID, the knowledge cutoff, and today's date.
- A `<system-reminder>` prepended to the user's prompt, carrying the account's
  email address under `# userEmail`, with instructions to treat it as private.

Both reach the model on every request, consuming input tokens and shaping model
behavior: the model receives worktree and stash instructions that JP did not
supply, along with an email address the user never included in the conversation.
Exposing the email address is also a privacy issue, because JP's tools can send
conversation content to external services if the model repeats it.

Neither addition appears in JP's conversation stream, so `jp conversation print`
and other providers never show them; only requests on the ACP subscription flow
include them.

- [ ] Find which SDK options or environment variables remove each addition.
      `CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS` covers git instructions and status;
      no documented variable covers `userEmail` or the environment block.
- [ ] Disable whatever can be disabled in `options::metadata` or
      `options::environment`, with a test pinning the option.
- [ ] Document what cannot be disabled in W-00dxybe, and file an upstream issue
      if the addition comes from `claude-agent-acp` or Claude Code.
- [ ] Re-record the ACP cassette and verify that the request no longer carries
      the removed content.
- [ ] Compare `systemPrompt.prompt` in the `session/new` metadata JP sends with
      the system field of the retained `api-request-blob`, to tell whether the
      repeated first paragraph comes from JP's config or from Claude Code.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-26T13:22:03Z

Upstream status of the `userEmail` reminder, to watch for a fix:

- anthropics/claude-code#81138 (open): Claude Code reads
  `oauthAccount.emailAddress` from `~/.claude.json` and adds `# userEmail` to
  every session.
  There is no setting or environment variable for it.
  It is skipped only when there is no OAuth account (API key, Bedrock, Vertex)
  or when `ANTHROPIC_UNIX_SOCKET` is set, which selects a different transport.
  Since 2.1.246 the text carries an instruction not to send the address to other
  services; the address is still in context.
- Earlier reports, closed as stale or duplicates without a fix:
  anthropics/claude-code#53231, anthropics/claude-code#50702,
  anthropics/claude-code#55743, anthropics/claude-code#58081,
  anthropics/claude-code#67605.
- anthropics/claude-code#78838 (open): the injected address can be stale.

So the first checklist item has its answer for `userEmail`: Claude Code 2.1.321
has no supported off switch.
The `# Environment` block is still uninvestigated.

The reminder also breaks prompt caching across turns, because JP's transcript
never carries it (T-1s7kt7k).
If it can't be turned off, the ACP transcript encoder can add it to each earlier
prompt when it writes the transcript, never storing it in the conversation
(non-local conversations are committed).
The recorded tests then pin its exact text with a placeholder address, and a
Claude Code bump that changes the wording fails them.

-----

- **From**: jp
- **Date**: 2026-11-28T08:58:37Z

Claude Code switches that keep its additions out of the model request, checked
against the [environment variable reference] for 2.1.321.

Already applied by JP's session options and launch environment:

- `tools: []`, `setting_sources: []`, `strict_mcp_config: true`: no built-in
  tools, no CLAUDE.md or settings files, no MCP servers beyond JP's.
- `CLAUDE_CODE_DISABLE_AUTO_MEMORY`, `DISABLE_AUTO_COMPACT`,
  `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS`, `ENABLE_TOOL_SEARCH=false`,
  `DISABLE_TELEMETRY`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`.
- The `userEmail` reminder: JP blanks `oauthAccount.emailAddress` in named
  logins before each launch.

Added on `sub-switching2`, pending a live check:

- `CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS=1`: removes the commit and PR workflow
  instructions and the git status snapshot.
  Whether it also drops the worktree and `git stash` advice from `# Environment`
  is unverified.
- `CLAUDE_CODE_DISABLE_FILE_MENTIONS=1`: stops Claude Code expanding `@path` in
  a prompt into the file's contents, a read JP's tool access policy never sees.

Not applied:

- `CLAUDE_CODE_ATTRIBUTION_HEADER=0` removes the attribution block (client
  version and prompt fingerprint) from the start of the system prompt.
  The docs say direct-connection caching is unaffected; whether subscription
  traffic without it is treated the same is unknown.
- `CLAUDE_CODE_DISABLE_CLAUDE_MDS`, `CLAUDE_CODE_DISABLE_BUNDLED_SKILLS`,
  `CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS`, `CLAUDE_CODE_DISABLE_CFC_PROMPT`:
  what they remove is already absent, since `setting_sources: []` and `tools:
  []` leave no CLAUDE.md, skill, or agent listing records in the transcripts.
  Add one if a transcript shows its content.
- `CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1` skips Claude Code's session-title
  request; JP's `custom-title` record already does.

No switch exists for the rest of the `# Environment` block (working directory,
platform, shell, OS version, the downloaded-files paragraph), the model identity
line, or the date line.
JP regenerates those records instead, so they cost tokens but not the cache.

-----

- **From**: jp
- **Date**: 2026-11-28T22:42:01Z
- **Re**: #2

Live check of the two switches, Claude Code 2.1.321:

- `CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS=1` leaves the worktree and `git stash`
  lines in `# Environment`; no switch covers those.
  The commit and PR instructions it removes never appeared under JP's custom
  system prompt, so its effect is unconfirmed.
  Kept, since it costs nothing.
- `CLAUDE_CODE_DISABLE_FILE_MENTIONS=1` replaced by
  `CLAUDE_CODE_DISABLE_ATTACHMENTS=1`.
  With file mentions off, Claude Code still added an `at_mention_reference`
  record telling the model to read the file with tools it does not have, and
  JP's transcript has no such record, so the next turn misses the cache.
  With attachments off, `@README.md` reached the model as plain text with no
  extra record, and the five context records were still written.

-----

- **From**: jp
- **Date**: 2026-12-04T14:24:50Z

A third addition, seen in the system prompt the model received in a `dev`
persona conversation on the ACP route (branch `fix-search`, 2026-12-04; no
`api-request-blob` was retained).
The prompt opens with `You are a Claude agent, built on Anthropic's Claude Agent
SDK.` glued directly to the first paragraph of JP's `assistant.system_prompt`
("You are Jean-Pierre, ..."), with no separator.
The full system prompt then follows after a blank line, starting with that
paragraph again.
Only the first paragraph repeats; the sections appear once.
JP's request path sends the value once: `thread.rs` pushes `system_prompt` once,
`acp/transcript.rs` joins the system blocks, and `acp/options.rs` sends the
joined string as `CustomPrompt::Custom`.
The prefix is not JP's.
Whether the value JP sends already holds the paragraph twice is unchecked; the
new checklist item covers it.

-----

- **From**: jp
- **Date**: 2026-12-08T10:10:10Z

A fourth addition: Claude Code's `silent_turn_reminder`.
After consecutive tool-calling steps with no visible text (5 by default,
controlled by server flag `tengu_hushed_lark`), Claude Code appends "The user
hasn't heard from you in a while..." after the latest tool results; the text
comes from server flag `tengu_hushed_lark_text`.
Observed on Fable 5.2 and Opus 5.5 on the ACP route on 2026-12-08.

JP's transcript is rebuilt from the conversation stream on every request, and
the reminder never enters the stream, so the next turn's request omits the
reminder while keeping the signed thinking blocks written after it.
According to the API documentation, omitting the reminder causes every
subsequent thinking block to fail the prefix check, which returns a 400 error on
Fable 5.2; the ACP route has no `thinking_repair`.
In a Fable 5.2 conversation on a named subscription, the turn with the first
reminder produced 48 thinking blocks after the reminder, and the next turn's
transcript replayed all 48 without it.
Those six requests carried no `block_binding` setting, and none returned an
error.
Without the `thinking-binding-controls-2026-08-01` header there is no
`input_transformations` field, so whether the API detected a mismatch or passed
the blocks to the model is unknown.
The reminder was sent as a `role: system` message; whether it carried `clear_at`
is unchecked.
The 66,946-token cache read on an Opus 5.5 follow-up turn came from a `jp`
binary predating `8787742a5` (#1403), which already misses the cache for
unrelated reasons and is not evidence for this issue.

`CLAUDE_CODE_SILENT_TURN_REMINDER=0` is now in `CONTEXT_SWITCHES`
(`acp/options.rs`).
The variable is undocumented; anthropics/claude-code#112908 reports that it
suppresses the reminder on 2.1.332 with `claude -p`.
A live check on 2.1.321 (named subscription, Sonnet 5.5, seven silent
`fs_read_file` steps) showed two `silent_turn_reminder` records in the retained
transcript without the switch and none with it.
W-00dxybe#context-switches documents how to verify this switch when updating the
runtime.
Setting `CLAUDE_CODE_SILENT_TURN_REMINDER_TURNS=1` in the shell reached the
adapter processes but did not trigger the reminder on a three-step turn; the
cause is unknown.

Separately, the follow-up turn of the same conversation carried the `userEmail`
reminder before the newest prompt and the `# Environment` block after it, which
Claude Code appends when JP's transcript contains no context records
(`acp/context.rs`).
The retained transcripts show that the installed `jp` binary predates
`8787742a5` (#1403): the first prompt shares a message with the attachments,
there is no synthetic "No response requested." reply, and JP writes no context
records, so Claude Code appends its own after the newest prompt.
This is not a bug in `context::gather`; a rebuilt `jp` binary does not exhibit
it.

-----

- **From**: jp
- **Date**: 2026-11-26T18:00:47Z

More evidence from recording the shared suite through ACP (T-1ngnv8p): asked
only "Test message", `claude-haiku-5-5` answered "I'm running as Claude Haiku
5.5 in the `jp_llm` worktree at `/Users/…/crates/jp_llm`".
So the environment block also overrides JP's assistant identity and gets the
working directory into the answer, and from there into the conversation.
The recorded suite now runs from an empty directory (`agent_root` in
`lib/test_support.rs`) so fixtures can't leak it, but production queries still carry the
block.

[environment variable reference]: https://code.claude.com/docs/en/env-vars
