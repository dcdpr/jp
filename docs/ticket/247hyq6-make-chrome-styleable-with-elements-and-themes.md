# Make chrome styleable with elements and themes

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_term
- **Label**: relevant-rfd=084
- **Label**: relevant-rfd=154
- **Label**: type=pre-rfd

Markdown is styled one element at a time: `style.markdown.elements.*` sets the
colors and text attributes of each, the default follows the terminal, and a
named theme can color every element ([RFD 154]).
The chrome JP draws around a conversation has none of this.
Its colors and attributes are fixed in code, mostly through `crossterm`'s
`Stylize`.

[RFD 084] deferred this ("Migrating `tool_call`, `reasoning`, and other style
sections to `Style`"), and the two theming drafts that RFD 154 replaces proposed
chrome scopes without settling them.
This ticket records how chrome can reuse what markdown has, so that design is
not redone.

## Existing chrome

At least:

- Role headers (`jp_cli::render::chat`): a bold label and a dim suffix.
- Tool calls (`jp_cli::render::tool`): the tool name yellow and bold, argument
  keys dim, the `open in editor` and `copy to clipboard` links red.
- Tool prompts (`jp_cli::cmd::query::tool::prompter`): the tool name yellow and
  bold, the server or plugin name blue and bold.
  `inquire` draws the rest of a prompt.
- The inline reply editor (`jp_inquire::inline_reply`), styled with
  `nu_ansi_term`.
- Notices: `WARN` yellow and dim (`jp_cli::output`).
- Timers, progress rows, and the reasoning window, drawn in status regions.
- Tables and detail views of commands, among them a gray (`245`) in `jp
  conversation ls` and an orange (`208`) in `jp doctor`.

Two parts of chrome are configurable, both as one color:
`style.reasoning.background`, and the per-tool backgrounds in #1380 (open).
The other settings (`style.tool_call.*`, `style.reasoning.display`,
`conversation.tools.*.style.*`) control what is shown, not how it is colored.

## What the markdown design already provides

- **The style of one element.** `Style`, `ElementColor`, and `Intensity` in
  `jp_md::style` depend only on `jp_term` (`AnsiState`, `Color`).
  They move to `jp_term` when chrome becomes their second user, and the config
  leaf types (`ElementStyleConfig` and its siblings) move out of
  `style::markdown` the same way.
- **The layers.** A chrome element resolves as a markdown element does: JP's
  default, then a theme, then the user's keys.
- **The default.** Chrome already uses the terminal palette entries with bold
  and dim, apart from at least the two fixed colors above, so the rule that a
  text color is a palette entry holds without change.
- **The theme keys.** `style.markdown.elements.theme` and `code_block.theme`
  form a chain in which an unset key follows the one above it.
  A `style.theme` key above them extends the chain without breaking a config
  file.
- **The key layout.** `style.<section>.elements.<element>`, next to the settings
  a section already has.

## What is new

- **Element names.** Each name is a config key, so it is a public contract.
  Start from the elements drawn in every conversation: the role header, the tool
  call header, argument keys and values, timers, and notices.
- **Theme colors for chrome.** A theme file has no color for a tool name.
  `gruvbox-dark` and `ansi` both define colors for function names, strings,
  comments, and diff states (inserted, deleted, changed), which map cleanly to
  tool names, argument values, dim text, and success, error, or warning
  indicators.
  Coverage across other themes has not been checked.
- **Call sites.** Chrome is styled where it is printed, across many files in
  `jp_cli`.
  Each element moves from a `Stylize` call to a lookup in a resolved stylesheet.
- **Prompts and the inline editor.** `inquire` and `reedline` take style types
  of their own (`RenderConfig`, `nu_ansi_term::Style`), so a `Style` is
  translated into them in `jp_inquire`.

## Open questions

- Which elements get a name first, and how they are grouped into sections.
- Whether `style.reasoning.background` and the per-tool backgrounds become `bg`
  keys of elements.
- Whether one theme colors markdown and chrome by default, or chrome takes a
  theme only when `style.theme` names one.
- Whether a per-tool style (`conversation.tools.*.style`) can override a chrome
  element for one tool.
- Whether plugin output can use the same elements.

## Done when

An RFD draft names the first elements and answers the open questions.

[RFD 084]: ../rfd/084-markdown-display-modes-and-element-styling.md
[RFD 154]: ../rfd/154-markdown-colors-follow-the-terminal-by-default.md
