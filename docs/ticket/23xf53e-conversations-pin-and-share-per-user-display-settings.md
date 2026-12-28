# Conversations pin and share per-user display settings

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-16
- **Label**: domain=conversation
- **Label**: package=jp_config
- **Label**: relevant-rfd=141
- **Label**: type=pre-rfd

A conversation stores the whole resolved `AppConfig` when it is created, program
defaults included, and its workspace projection commits that config to the
repository.
Part of that config describes the conversation: its model, tools, attachments,
and instructions.
Part of it describes the person reading the conversation and their terminal: the
syntax highlighting theme, the colors of markdown elements, the wrap width, and
`user.name`.
The second part is pinned like the first and shared with everyone who checks out
the conversation.

One thing is settled: markdown colors should not normally be shared between
users.
What to do about it is open, and this ticket records the problem and the
directions raised so far without choosing one.
It came out of the theming discussion under T-1xfj8xb.

## What goes wrong

- **One user's styling affects other users.** A projected conversation carries
  its creator's theme and element colors, and a teammate who continues it gets
  them on their own terminal.
- **A changed default reaches only new conversations.** `style.markdown.theme`
  defaulted to `gruvbox-dark` until 2026-12-09 and to `auto` since.
  A conversation created under the first default stores `gruvbox-dark` and
  renders code in `gruvbox-dark` even on a light terminal.
  The theming work changes the default again, which leaves three generations of
  conversations that each look different.
- **A preference set later does not reach existing conversations.** A theme set
  in the user-global config applies only to conversations created afterward.
- **A stored value can be wrong on the next terminal.** A conversation continued
  on another machine keeps the values of the terminal it was created on.
- **`user.name` may attribute a turn to the wrong person.** A chat request
  records its author from the resolved `user.name` (`jp_cli::cmd::query`), and
  the comment there says this is so each turn is attributed correctly when
  teammates continue a conversation.
  A conversation pins `user.name` like any other set field, so a teammate
  continuing a projected conversation would resolve the creator's name.
  This has not been confirmed with a test.

## Directions raised

No direction has been chosen.

- **Namespaces a conversation does not store.** A `config.*` namespace that
  stays out of conversations is being built separately (#1462).
  A `user.*` namespace would work the same way, and per-user settings would move
  under it (`user.style`), or all of `style.*` would be omitted from the stored
  config.
  It is the easiest rule to explain.
  It makes these settings follow the config files on every run, which is the
  implicit inheritance a conversation otherwise avoids.
- **A full config per conversation, with the per-user part kept out of the
  workspace projection.** A conversation still holds a complete `AppConfig` and
  never inherits implicitly after it is created.
  The per-user part lives only in the user-local copy.
  Another user who opens the conversation has no local per-user config for it
  and falls back to their own configuration or the defaults.
  This is where the discussion ended.
- **Defaults pinned, configured values followed.** A conversation keeps the
  program defaults it was created with, so a changed default does not reach it.
  A value set in the workspace or user-global config is picked up on the next
  run of the conversation and stored from then on.
  This option was raised and set aside in the same discussion.

## Constraints

- **`style.*` holds both kinds of setting.** Personas set
  `style.reasoning.display` and `style.tool_call.show`: the `committer` persona
  hides reasoning and tool calls, and that belongs to the conversation the
  persona was applied to.
  `style.markdown.theme`, `style.markdown.elements.*`,
  `style.markdown.wrap_width`, and `style.typewriter` describe the reader's
  terminal and taste.
  The line runs between keys, not between sections.
- **Config changes are events.** A value set with `--cfg` on an existing
  conversation is a config delta in the event stream, and the event stream is
  projected.
  Keeping the per-user part of the base config out of the projection does not
  keep a per-user delta out of it.
- **Existing conversations already store these keys** in `base_config.json` and
  in config deltas ([RFD 144]).

## Open questions

- Which keys are per-user.
  The theme, element colors, and `user.name` are; `style.reasoning.display` is
  not.
  `editor.*`, `interrupt.*`, `style.sanitize`, and `style.markdown.display` need
  a decision.
  Tool styles live outside `style`, under `conversation.tools.*.style`, and also
  need a decision.
- What the per-user part of a conversation is for a user who did not create it:
  resolved from their configuration on every run, or taken from it once and
  pinned from then on.
- What `--cfg` and a persona do when they set a per-user key on a conversation.
- How the rule reads next to [RFD 141], under which config files and environment
  stop filling gaps in an existing conversation, and how a turn delegated from a
  plugin host resolves the per-user part.
- How the user-local copy and the workspace projection stay in step when one
  holds a file or a field the other does not ([RFD 031]).
- How this relates to T-0ez94ae, which asks for one field of a conversation to
  track the workspace config.

## Done when

An RFD draft picks a direction and answers the open questions, or this is closed
with the reason for leaving conversations as they are.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-28T13:14:36Z

Findings from the multi-frontend and remote-host design exploration:

- **Per-frontend vs. cross-frontend presentation keys.** When CLI, browser, and
  mobile frontends attach to the same conversation, frontend-specific settings
  (`editor.*`, terminal colors, typewriter delays) fit per-frontend
  configuration (`plugins.frontend.<name>.options` with plugin-advertised JSON
  Schemas).
  Cross-frontend presentation choices (`style.reasoning.display`,
  `style.tool_call.show`) need a typed shared section owned by JP rather than
  overloading `'*'` defaults.
- **Top-level exclusion lists miss local keys in shared sections.** Splitting
  shared and local-only settings strictly by top-level section (`style`,
  `editor`, `plugins`, `user`) misses personal preferences and machine-specific
  settings inside other sections, such as `conversation.tools.<name>.run`,
  `conversation.tools.<name>.style`, and `providers.*`.
- **`--local-cfg` plus an unpinned user display overlay.** Choosing the scope at
  write time (`--local-cfg` vs. `--cfg`) lets a user persist a user-local
  override for a conversation without projecting it.
  An unpinned user-local display overlay applied above stored conversation state
  lets user-global theme edits reach existing conversations and override a
  teammate's projected `[style]` settings (an explicit carve-out from [RFD
  141]).
- **Non-projected sidecar file over inline stream stripping.** Local config
  deltas can be stored in a sidecar file inside the User-Workspace Directory
  alongside `metadata.local.json` ([RFD 114]) and the query draft, anchored by
  `EventId` ([RFD 097]) so forks and replays preserve history.
  Keeping `events.json` identical between user-local storage and
  `.jp/conversations/` prevents mtime-based load selection from dropping local
  deltas after `git pull` and prevents older versions of `jp` from projecting
  unknown inline entry kinds.
- **Workspaces without user-local storage.** Following existing user-local
  degradation rules, local-only overrides apply only to the current invocation
  rather than writing to `.jp/conversations/`.

[RFD 031]: ../rfd/031-durable-conversation-storage-with-workspace-projection.md
[RFD 097]: ../rfd/097-stable-event-identifiers.md
[RFD 114]: ../rfd/114-plugin-workspace-scope-and-addressing.md
[RFD 141]: ../rfd/141-conversations-resolve-from-their-stored-config.md
[RFD 144]: ../rfd/144-stored-conversation-format-compatibility.md
