# Offer a theme choice in jp init

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: relevant-rfd=044
- **Label**: relevant-rfd=154
- **Label**: type=feature

`jp init` asks for a tool run mode, a model, and a display name.
It does not mention colors or themes.

After T-2473khm, the default follows the terminal and requires no choice.
The picker is for a user who wants a named theme: for code blocks
(`style.markdown.elements.code_block.theme`), for all of markdown
(`style.markdown.elements.theme`, T-2473p7w), or neither.

## Settled

- **The choice is written to the user-global config**, as `user.name` is
  (`maybe_ask_and_persist_user_name` in `jp_cli::cmd::init`).
  The workspace's `.jp/config.toml` is shared, and a theme is one user's
  preference.
- **Keeping the terminal's colors is the first option**, and writes no key.

## Open questions

- What the preview shows: a sample of markdown drawn in each theme, or the names
  alone.
- Whether to ask when the user-global config already names a theme, or when `jp
  init` runs without a terminal.
- How it fits [RFD 044], which redesigns `jp init`.
- A theme picked here reaches every conversation that has no theme of its own,
  because unset keys are filled from config files on the next run
  (`ConfigPipeline::partial_with_conversation`).
  Conversations with a theme set at creation or via `--cfg` keep their theme.
  If [RFD 141] is accepted, config files will no longer fill existing
  conversations, so a theme picked here will apply only to conversations created
  afterward.
  T-23xf53e tracks which behavior is right.

## Order

After T-2473khm, and after T-2473p7w for the markdown option.

[RFD 044]: ../rfd/044-workspace-initialization.md
[RFD 141]: ../rfd/141-conversations-resolve-from-their-stored-config.md
