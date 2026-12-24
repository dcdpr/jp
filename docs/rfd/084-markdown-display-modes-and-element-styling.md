# RFD 084: Markdown Display Modes and Element Styling

- **Status**: Implemented
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-05-12
- **Extends**: [RFD 004]
- **Extended by**: [RFD 154]
- **Summary**: Styles terminal markdown source by default, adds a rendered
  display mode, and adds `style.markdown.elements.*` for per-element styling.

## Summary

This RFD gives terminal markdown two display modes and a stylesheet.
`source` (the default) keeps every markdown syntax character, dims it, and
styles the text it marks; `rendered` replaces the syntax characters with
formatted terminal output.
A `MarkdownStyleSheet` in `jp_md` holds a structured `Style` for every element
the renderer styles, and `style.markdown.elements.*` overrides one element at a
time: its colors and text attributes, its marker text, or its display mode.

## Motivation

The terminal markdown renderer in `jp_md` hard-codes styling decisions in the
AST walker using fixed SGR constants from `ansi.rs`:

- Headings use `BOLD_START`/`BOLD_END` regardless of level.
- Heading `#` glyphs are emitted unstyled while the heading text is bold, with
  no way to style the marker and text separately.
- Bullet markers (`-`, `*`) and ordered-list markers are unstyled.
- Inline code supports a background override (via `inline_code_bg`), defaulting
  to the theme background, but has no foreground setting.
- Blockquote bodies use the syntect theme's gutter foreground, and the `>`
  marker cannot be styled separately from the body.
- Thematic breaks, links, task checkboxes, and table borders have no
  configurable styling.

The one configurable attribute, inline code background, required threading
`Option<(String, String)>` through `Formatter`, `TerminalFormatter`, the table
formatter, and the render-site wiring in `jp_cli::render::chat`.
Adding further attributes (inline code foreground, per-level heading colors, dim
bullets) in the same way grows the `Formatter` builder and the config schema by
one scalar per attribute.

A structured style representation also simplifies state restoration in the
renderer.
`AnsiState` already tracks bold, italic, underline, strikethrough, `fg`, and
`bg` across wrap breaks (commit `b5bb5eff`), but the renderer only special-cases
a single snapshot/restore for blockquote `fg`.
A push/pop style stack unwinds overlapping element styles in order without
duplicating snapshot logic per element.

The renderer also writes every syntax character of the source: `**` around bold
text, backticks around inline code, fences around code blocks, and
`[label](url)` for links.
The styling already says what those characters say, so in a terminal they add
characters to read without adding information.
[glamour], the renderer behind `gh pr view`, shows the alternative: styled text
with the syntax characters omitted.
But prose copied out of the terminal into a markdown document is a common use of
JP's output, and it only stays markdown while the characters are there.
Keeping the syntax characters by default (dimmed so the styled text stands out)
preserves copyable markdown while keeping the rendered view one setting away.

## Design

### Display modes

`style.markdown.display` selects how markdown is shown in a terminal.

| Element                                    | `source` (default)                                           | `rendered`                                                                    |
| ------------------------------------------ | ------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| Strong, emphasis, underline, strikethrough | dim delimiters around the styled text                        | style only                                                                    |
| Inline code                                | dim backticks, in the code colors                            | padded span in the code colors                                                |
| Heading                                    | dim `#` marker; bold, `h1` to `h3` colored                   | `h1` without a marker, lower levels with a dim one; the same colors           |
| Bullet list item                           | dim `-`                                                      | dim `•`                                                                       |
| Task list item                             | dim `-`, then `[ ]`, `[x]`                                   | `☐`, `☑` in place of the bullet                                               |
| Blockquote                                 | dim `>`                                                      | dim `│`                                                                       |
| Code block                                 | dim fences, the language in the code color                   | shaded block: a line with the language, the code, an empty line               |
| Link                                       | `[label](url)`: dim brackets, blue underlined label, dim URL | underlined label, then the dim URL in parentheses unless the label is the URL |
| Table                                      | markdown table: dim pipes, bold header                       | a box with a line around every cell                                           |
| Thematic break                             | as `hr_style` draws it, dim                                  | the same                                                                      |

Text copied from `source` output is still valid markdown; text copied from
`rendered` output is not.
In exchange, `rendered` output shows nothing that the styling already conveys.

- **Code blocks keep their line count.** The shaded block has a line where each
  fence was, so it takes the same number of lines in either mode.
- **Tables keep their column widths.** The box puts a `│` and a space on either
  side of every cell, as the markdown table does with `|`, so a cell wraps at
  the same place in both.
  The box takes more lines: one above, one below, and one between each pair of
  rows.
- **A link's URL stays on screen.** The label is the author's choice of words,
  and in an assistant's reply the author is untrusted ([RFD 096]).
  A label reading `github.com` over a link to another host is only caught while
  the URL is printed next to it.
- **Unstyled output is always `source`.** Rendered mode relies on ANSI styling
  to replace markdown syntax.
  Piped and redirected output has no styling, so it always uses `source` and
  ignores the `text` and `display` overrides below.
- **Only the transcript is rendered.** The display mode applies to what the chat
  renderer writes: replies, reasoning, and user messages, live and in `jp
  conversation print`.
  Tool results, plugin output, and `--quote` are shown as source.

### Per-element configuration

```toml
[style.markdown]
display = "source" # source | rendered

[style.markdown.elements.heading.h1]
fg = "#fb4934"
intensity = "bold"

# A third-level heading without the color it has when rendered.
[style.markdown.elements.heading.h3]
fg = "inherit"

# No marker in front of a second-level heading.
[style.markdown.elements.heading_marker.h2]
text = ""

[style.markdown.elements.bullet_marker]
text = "-"
fg = "#83a598"

# Inline code as a padded span, whatever `display` says.
[style.markdown.elements.inline_code]
display = "rendered"
bg = "#3c3836"

[style.markdown.elements.table]
display = "rendered"

# Syntax characters as bright as the text around them.
[style.markdown.elements.delimiter]
intensity = "inherit"

[style.markdown.elements.math]
fg = "yellow"
```

Every key is optional, and one left unset keeps what the display mode gives the
element.
There are three kinds of key:

- **Style keys**, on every element: `fg`, `bg`, `intensity` (`normal`, `bold`,
  `dim`, or `inherit`), `italic`, `underline`, and `strikethrough`.
  `fg` and `bg` accept an ANSI 256-color index (`244`), a named ANSI color
  (`"yellow"`, `"bright_yellow"`), or a hex RGB string (`"#3c3836"`).
  They also accept `"default"`, the terminal's own color, and `"inherit"`, the
  color of the surrounding text.
  `inherit` is how a default is dropped: a color or an intensity set to it loses
  what the display mode gives the element.
- **`text`**, on markers: the characters the marker is rendered as.
  The renderer appends a trailing space, strips control characters, and omits
  the marker when `text` is empty.
- **`display`**, on elements that markdown writes between delimiters: `rendered`
  or `source` for that element alone.
  An element shown in the other mode also takes that mode's default style.

| Element                                                                                                               | Keys                                                 |
| --------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| `heading.h1` to `h6`, `ordered_marker`, `math`, `thematic_break`, `blockquote.body`, `delimiter`                      | style keys                                           |
| `heading_marker.h1` to `h6`, `bullet_marker`, `blockquote.marker`, `task_checkbox.checked`, `task_checkbox.unchecked` | style keys, `text`                                   |
| `strong`, `emph`, `underline`, `strikethrough`, `inline_code`                                                         | style keys, `display`                                |
| `code_block`                                                                                                          | `display`, `bg`, and `label` with style keys         |
| `link`                                                                                                                | `display`, and `label` and `url` with style keys     |
| `table`                                                                                                               | `display`, and `border` and `header` with style keys |

A key an element has no use for, such as `strong.text`, is rejected.

`delimiter` styles the syntax characters around an element shown as source:
`**`, `*`, `~~`, `__`, backticks, code fences, and the brackets of a link.
They are written outside the style of the text they mark, so `**` is dim rather
than bold.

`style.inline_code.background` is replaced by
`style.markdown.elements.inline_code.bg` (see "Removed keys").

### `jp_md` API

`jp_md::style` holds the stylesheet, and `jp_md::display` the choice of
characters:

```rust
// jp_term::color, re-exported from jp_md::style
pub enum Color {
    Ansi256(u8),
    Rgb { r: u8, g: u8, b: u8 },
}

// jp_md::style
pub enum ElementColor {
    Inherit,      // the color of the surrounding text
    Default,      // the terminal's own color
    Color(Color),
}

/// Bold and dim are one setting: a terminal closes both with SGR 22.
pub enum Intensity {
    Inherit,      // as heavy as the surrounding text
    Normal,
    Bold,
    Dim,
}

pub struct Style {
    pub fg: Option<ElementColor>,
    pub bg: Option<ElementColor>,
    pub intensity: Option<Intensity>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
}

pub struct MarkdownStyleSheet {
    pub heading: HeadingStyles,            // h1 to h6
    pub heading_marker: HeadingStyles,     // h1 to h6
    pub bullet_marker: Style,
    pub ordered_marker: Style,
    pub task_checkbox: TaskCheckboxStyles, // checked, unchecked
    pub inline_code: Style,
    pub math: Style,
    pub code_block: CodeBlockStyles,       // background, label
    pub blockquote: BlockquoteStyles,      // marker, body
    pub link: LinkStyles,                  // label, url
    pub thematic_break: Style,
    pub delimiter: Style,                  // syntax characters shown as source
    pub strong: Style,
    pub emph: Style,
    pub underline: Style,
    pub strikethrough: Style,
    pub table: TableStyles,                // border, header
}

// jp_md::display
pub enum DisplayMode {
    Source,
    Rendered,
}

pub struct DisplayOverrides {
    pub heading_marker: HeadingMarkers,    // h1 to h6
    pub bullet_marker: Option<String>,
    pub quote_marker: Option<String>,
    pub checked: Option<String>,
    pub unchecked: Option<String>,
    pub strong: Option<DisplayMode>,
    pub emph: Option<DisplayMode>,
    pub underline: Option<DisplayMode>,
    pub strikethrough: Option<DisplayMode>,
    pub inline_code: Option<DisplayMode>,
    pub code_block: Option<DisplayMode>,
    pub link: Option<DisplayMode>,
    pub table: Option<DisplayMode>,
}

impl Formatter {
    pub fn display_mode(self, mode: DisplayMode) -> Self;
    pub fn display_overrides(self, overrides: DisplayOverrides) -> Self;
    pub fn style_sheet(self, sheet: MarkdownStyleSheet) -> Self;
}
```

Both the stylesheet and the overrides are sparse: an attribute at `None` is not
an override.
A `Formatter` starts in `DisplayMode::Source` with nothing overridden, so a
caller opts in to rendered output.

### Resolution

A `Formatter` resolves two values whenever its display mode, theme, or overrides
change, and the renderer reads only those:

- **`Markup`**, the characters every element is written with: what the display
  mode chooses, with `DisplayOverrides` on top.
- **The effective `MarkdownStyleSheet`**, built in four steps:
  1. The source preset: bold headings with `h1` to `h3` colored, dim markers and
     delimiters, bold strong text, italic emphasis, underlined and
     struck-through text, inline code and the code block label in the code
     colors, quoted text in the theme's gutter color, a blue underlined link
     label with a dim URL, a dim rule, dim table borders, and a bold table
     header.
  2. The rendered preset, laid over the source preset: a dim code block label,
     since the label line stands in for the fence that source shows dim.
  3. Each element takes its style from the preset of the mode it is shown in,
     which is the formatter's mode unless the element has a `display` of its
     own.
  4. The caller's stylesheet is laid on top, attribute by attribute.
     An attribute set to inherit replaces the preset's value like any other,
     which is what drops it.

The presets name their colors by the terminal's own palette entries, so headings
and links follow the user's color scheme.
Code is the exception, because it sits on a background: its foreground and
background both come from the syntax theme, so the two stay readable together
whatever the terminal's colors are.
Code in a block that is not highlighted, for want of a language or of a grammar
for it, takes the theme's plain foreground: the color highlighted code gives a
token the theme has no rule for.
The code background is the theme's background moved 15% of the way toward its
foreground, since a terminal set to the theme's own colors shows the theme's
background as no background at all.
The code foreground is the theme's color for inline raw markup, or for a string
literal when it has none.

The `ansi`, `base16`, and `base16-256` themes name colors through the terminal's
palette, which `jp_md::theme::terminal_color` decodes for element colors and for
highlighted code alike.
A theme with no background to offer, such as `ansi`, leaves a rendered code
block with its fences and marks inline code by its foreground alone.
A `bg` of `default` or `inherit` does the same: inline code is padded only on a
background color of its own, and a code block without one keeps its fences.

Steps 1 to 3 run inside `jp_md`.
`jp_cli` builds only the sparse overrides from user config and never inspects
the theme or the presets.

### Style composition

An element's style is applied on top of the attributes already active:

- **An attribute at `None`** keeps the surrounding context's value, and so does
  a color or an intensity at inherit.
- **`italic`, `underline`, and `strikethrough`** are independent: `Some(true)`
  turns the attribute on, and `Some(false)` turns it off inside text that has
  it.
- **`intensity`** is one SGR slot: bold (SGR 1) and dim (SGR 2) are both closed
  by SGR 22.
  `Bold` and `Dim` set the slot, and `Normal` clears it inside text that is bold
  or dim.
- **`fg` and `bg`** are innermost-wins.
  The default color is the terminal's own, whatever the surrounding text has: a
  span with `bg = "default"` inside a shaded region shows the terminal's
  background, on wrapped lines too.
- **Leaving an element** restores the attributes that were active when it was
  entered, opening bold or dim again after an SGR 22 where needed.
- **A marker** is drawn in its own style and takes only the background from the
  text around it, so a dim quote marker stays dim in front of colored quoted
  text.
  It takes the foreground or the intensity of that text where its style inherits
  them.
  A marker without a style, or with one that only inherits, is drawn like the
  text around it.

For example:

1. Inline code (`intensity: Some(Normal)`, `fg: Some(magenta)`) inside an `h1`
   heading (`intensity: Some(Bold)`, `fg: Some(red)`) renders as non-bold
   magenta, and the heading's bold red is back for the text after it.
2. A link label (`fg: Some(blue)`, no `intensity`) inside strong text renders as
   bold blue, and the text after it is bold in the surrounding color.

### Renderer

- **Attribute state.** `jp_term::ansi::AnsiState` tracks dim next to bold, and
  `transition_to` writes the escapes that take one state to another: only what
  differs, with bold or dim opened again after an SGR 22.
- **Style stack.** `TerminalWriter::push_style` applies a `Style` on top of the
  active state and records the state it replaced, and `pop_style` returns to it.
  `finish` asserts in debug builds that the stack is empty.
- **Markers and prefixes.** `write_marker` draws a marker in its own style.
  The line prefix (quote markers, list indentation) carries styled runs, so a
  quote marker keeps its style on the continuation lines of wrapped text.
- **Characters.** The AST walker takes every marker and every delimiter decision
  from `Markup` and every element style from the effective stylesheet, and
  styles no element through a fixed SGR constant.
- **Code blocks.** A rendered code block is written as raw lines on the code
  background: the label line, the highlighted code, and an empty line.
  Inside a blockquote or a list item, the label and closing lines open with the
  line prefix, quote bar included, as the fences do in source; the code lines
  open with as many spaces, so copied code has no markers.
  The band starts after the prefix on every line.
  The streaming helpers that the chat renderer drives line by line
  (`render_code_block_start`, `render_code_line`, `render_code_block_end`)
  produce the same lines.
- **Tables.** The table formatter draws on one of two grids, the markdown pipes
  or the box.
  Both spend three columns per cell and one to close the row, so column fitting
  gives a cell the same width in each.
  In the markdown table a header cell is truncated with `…`, so the line under
  the header stays directly beneath it, and a continuation line of a wrapped row
  opens with `┆`; the box wraps its header and needs no marker.
  A cell is rendered on the region's background without a fill, and the table's
  escapes take no columns, so a region filled to a fixed column fills every row
  to it.
- **Streaming.** Paragraph streaming ([RFD 089]) advances only at an inline
  ground state, so a streamed chunk never ends inside a delimiter pair, and
  leaving the delimiters out does not change which prefix of a paragraph is
  stable.

### Configuration types

`jp_config::style::markdown::elements` mirrors the keys above with three leaf
types (`ElementStyleConfig`, `MarkerStyleConfig` with `text`, `SpanStyleConfig`
with `display`) and one grouped type per multi-part element.
Every leaf is optional and has no default, so an unset key is a gap in a
conversation's stored config that the config files can still fill later.
Fixed fields (`h1` to `h6`) stand in for runtime range checks: `heading.h7` is
rejected as an unknown key.
One macro implements the four config traits (`AssignKeyValue`,
`PartialConfigDelta`, `FillDefaults`, `ToPartial`) for each type.
`fg` and `bg` are an `ElementColor` (`jp_config::types::color`), which reads a
color, `default`, or `inherit`.

`style.markdown.display` has a default, so a new conversation stores it like any
other resolved setting.
A conversation created before the setting existed stores no value and takes the
default.

CLI assignment uses path segments per the `KvAssignment` convention:

```sh
jp query --cfg style.markdown.display=source
jp query --cfg style.markdown.elements.heading.h1.fg="#fb4934"
jp query --cfg style.markdown.elements.bullet_marker.text=-
jp query --cfg style.markdown.elements.inline_code.display=source
```

### Translation in `jp_cli`

`jp_cli::format::markdown` is the one place that turns the config into `jp_md`
types: `display_mode`, `display_overrides`, and `style_sheet`.
`formatter_from_config` in `jp_cli::render::chat` builds the chat renderer's
formatter from them.
It passes the display mode and the overrides only when the output is styled.
Plugin output takes the stylesheet and stays in source mode.
`ToolRenderer` builds its own formatter from the theme alone, and terminal
chrome owned by `jp_cli` (role headers, the reasoning timer, tool-call labels,
progress indicators) keeps its existing styling path.

### Removed keys

`style.inline_code.background` is replaced by
`style.markdown.elements.inline_code.bg`, and the `style.inline_code` section is
gone.
A config file, `--cfg` argument, or `JP_CFG_*` variable that still names it is
rejected like any other unknown key.

Stored conversations are the exception, since their configs cannot be edited by
hand.
When a conversation's stored config is read, `jp_conversation::compat` moves a
value under the old key to the new one, keeping a value already there, before
the config is deserialized.

## Drawbacks

- **Rendered output is not markdown.** Text copied out of the terminal has lost
  its emphasis, link, and code markup, and a rendered table does not parse as
  one.
  `display = "source"`, for everything or for one element, is the way back.
- **Source output looks different after upgrading.** Its characters are
  unchanged, so copied text is the same, but syntax characters are dim and
  headings, inline code, and links are colored.
- **Rendered output leans on the terminal.** With the syntax characters gone, a
  terminal that does not draw dim, italic, or 24-bit color loses distinctions
  that `source` output still carries in its characters.
- **Style composition is a user-visible contract.** The rules under "Style
  composition" are part of the config contract once shipped.
  Tests for nested elements, such as inline code inside bold text, pin them.
- **Stack discipline invariant.** Every `push_style` requires a matching
  `pop_style` across comrak's pre-order and post-order traversal, which is
  harder to audit visually than symmetric `START`/`END` constant pairs.
  The debug assertion in `finish` catches a mismatch.
- **A removed key breaks old config files.** A config file or command line that
  sets `style.inline_code.background` fails to load until it names the new key.
- **A large config schema.** `style.markdown.elements.*` adds about 200 leaf
  keys.

## Alternatives

### A. Incremental scalar knobs

Add builder methods such as `Formatter::heading_fg(level, color)`,
`Formatter::bullet_fg(color)`, and `Formatter::inline_code_fg(color)` on demand,
each with a matching `style.markdown.heading_h1_fg`-style config key.

Rejected because the Cartesian product (~30 leaf slots by ~6 attributes) makes
the builder and config schema unwieldy, and each addition touches `Formatter`,
`TerminalFormatter::new`, its `Debug` impl, the config schema, the assignment
glue, and `formatter_from_config`.

### B. Adopt `termimad`'s `MadSkin`

`termimad` models per-element terminal styling with `MadSkin`, `LineStyle`, and
`CompoundStyle`, which served as a reference for `Style` and
`MarkdownStyleSheet`.

Adopting `termimad` directly was rejected because it ships its own parser,
soft-wrapper, and table renderer without a streaming API, whereas `jp_md` is
comrak-based with ANSI-aware soft-wrapping, default-background fills for
reasoning blocks, OSC-8 file/copy links, and a streaming code-block API consumed
by `jp_cli::render::chat`.
Importing `termimad` for the `MadSkin` schema structs alone would add an
unnecessary crate dependency.

### C. Map directly onto the syntect theme

Reuse `syntect::highlighting::Theme` scopes (such as `markup.heading`) for
element coloring.
Rejected because syntect themes target tokenized source code rather than
block-level markdown: they have no scopes separating the `#` glyph from heading
text or styling bullet markers, and coupling markdown element appearance to code
syntax highlighting prevents configuring the two independently.

### D. Free-text delimiters on every element

[glamour] gives every element a prefix and a suffix, so a user can write inline
code between any two strings.
Rejected for elements written between delimiters: the decision a user faces is
whether to see the markdown or its result, arbitrary delimiters produce output
that is neither, and a shaded code block or a table drawn with lines is not a
prefix and a suffix.
A marker is one string in front of a line, so markers do take free text.

### E. Two booleans: show syntax, apply styling

Splitting the display mode into "show the syntax characters" and "style the
text" gives four combinations, of which one (no syntax, no styling) discards the
markup entirely.
Whether output is styled is already decided by the output channel, so the
markdown config needs only the syntax axis.

## Non-Goals

- **Replacing the syntect theme.** Code-block bodies continue to use the syntect
  theme selected via `style.markdown.theme`.
  The stylesheet affects only markdown elements (headings, lists, etc.), not
  tokens inside fenced code.
- **Rendering tool results, plugin output, or `--quote`.** They are shown as
  source.
- **Migrating `tool_call`, `reasoning`, and other style sections to `Style`.**
  `Style` is reusable, but folding existing style sections into it is deferred
  to a follow-up.
- **Adapting to the terminal.** The renderer emits the configured SGR sequences
  (24-bit RGB, ANSI 256, italic, dim) as they are, without probing terminal
  support, and the presets have no light and dark variants: the code colors
  follow `style.markdown.theme` (T-1xfjaaz).
- **Clickable links.** A rendered link is text.
  Wrapping the label in an OSC 8 hyperlink while keeping the URL on screen is
  tracked in T-1xfj8xa.
- **Free text for every character.** The number of an ordered list item and the
  characters of a rule (`hr_style`) are not configurable through `elements`.
- **Styling every comrak node.** Footnote definitions and references, wiki
  links, images, raw/HTML inline and block content, front matter, and escaped
  tags are written as source, unstyled, in both modes.

> [!TIP]
> [RFD 154] makes markdown follow the terminal by default, and replaces
> `style.markdown.theme` with `style.markdown.elements.theme` and
> `style.markdown.elements.code_block.theme`.

## Risks and Open Questions

- **Config key naming.** `style.markdown.elements` was chosen over
  `style.markdown.colors` (elements also control `intensity`, `italic`,
  `underline`, `strikethrough`, and their characters) and over flat per-element
  keys under `style.markdown.*` (which would conflict with scalar fields such as
  `wrap_width`, `theme`, and `hr_style`).
- **Stack-discipline regressions.** A `push_style` without a matching
  `pop_style` leaks styling into subsequent output.
  Mitigated by the debug assertion in `TerminalWriter::finish` that the stack is
  empty, plus per-element tests comparing exact ANSI byte sequences.
- **Nested lists under a custom marker.** The streaming buffer indents a nested
  list item by the columns of the source, so a `bullet_marker.text` that is not
  one column wide misaligns streamed nested items (T-1xfj97z).
- **Ambiguous-width glyphs.** `•` and `│` have ambiguous East Asian width.
  A terminal set to draw ambiguous characters two columns wide puts the text
  after them one column further right than the renderer assumes; `text` replaces
  them.

## Implementation Plan

All four phases are implemented.

### Phase 1: `Style` and the writer stack

- Add `jp_md::style` with `Style`, `Intensity`, `Color`, and
  `MarkdownStyleSheet` as sparse override types with an empty `Default`.
- Track dim in `AnsiState` and add `transition_to`, which handles the SGR 22
  reset shared by bold and dim.
- Add `TerminalWriter::push_style` / `pop_style` with the `Vec<AnsiState>`
  snapshot stack and the empty-stack debug assertion in `finish`,
  `write_marker`, and styled runs in the line prefix.
- Resolve the source preset inside `jp_md`, reproducing the output of the fixed
  SGR constants it replaces.
- Decode the palette-indexed colors of the `ansi`, `base16`, and `base16-256`
  themes for element colors and highlighted code.
- Remove `Formatter::inline_code_bg` and bridge `style.inline_code.background`
  into the stylesheet inside `formatter_from_config`.

### Phase 2: Display modes and the config surface

- Add `jp_md::display` with `DisplayMode`, `DisplayOverrides`, and the resolved
  `Markup`, and the rendered preset.
- Render code blocks (in one call and streamed), links, tables as a box, and
  task items for `DisplayMode::Rendered`.
- Style source output: dim syntax characters through the `delimiter` slot, and
  the colors of headings, inline code, and links.
- Add `style.markdown.display`, defaulting to `source`, and
  `style.markdown.elements.*` with `PartialConfigDelta`, `FillDefaults`,
  `AssignKeyValue`, and `ToPartial`.
- Add `jp_cli::format::markdown` and use it from the chat renderer and plugin
  output.

Depends on Phase 1.

### Phase 3: Clearing a default

- `fg` and `bg` accept `"default"`, which resets the channel to the terminal's
  own color (SGR 39 / 49), and `"inherit"`, which drops the preset's color so
  the surrounding context shows through.
  `intensity` accepts `"inherit"`, which drops a preset's bold or dim the same
  way.
- `jp_md::style` models both as variants next to a color (`ElementColor`), so
  `None` keeps meaning "no override".
- A marker takes the foreground or the intensity of the text around it where its
  style inherits them.
- `Color` moves to `jp_term::color`, and `DefaultBackground` (used for
  `style.reasoning.background`) carries one in place of a prebuilt SGR
  parameter.
  `jp_cli::format::color_to_bg_param` is removed.

Depends on Phase 2.

### Phase 4: Remove `style.inline_code.background`

- Remove `InlineCodeConfig` and the `style.inline_code` section, and the Phase-1
  bridge in `formatter_from_config`.
- Rewrite the old key to `style.markdown.elements.inline_code.bg` in
  `jp_conversation::compat`, for stored conversation base configs and config
  delta events, keeping a value already at the new key.
- Record the mapping (`style.inline_code.background` ->
  `style.markdown.elements.inline_code.bg` and
  `JP_CFG_STYLE_INLINE_CODE_BACKGROUND` ->
  `JP_CFG_STYLE_MARKDOWN_ELEMENTS_INLINE_CODE_BG`) in the commit that removes
  the key, which is where the change log is generated from.

Depends on Phase 2.

## References

- [RFD 004]: original decision to maintain a custom comrak-based terminal
  renderer in `jp_md`, which this RFD extends.
- [RFD 089]: streaming paragraph rendering, whose inline ground-state scan keeps
  streamed output stable when delimiters are left out.
- [RFD 096]: terminal output sanitization for untrusted content, the reason a
  rendered link keeps its URL on screen.
- `jp_md::render::TerminalFormatter`: the AST walker that reads its characters
  from `Markup` and its styles from the stylesheet.
- `jp_term::ansi::AnsiState`: the state-tracking primitive that the writer style
  stack builds on.
- [glamour]: the renderer behind `gh pr view`, the reference for the rendered
  look and for alternative D.
- `termimad`'s `MadSkin`: referenced as schema inspiration; not adopted.

[RFD 004]: 004-streaming-markdown-parser-and-terminal-renderer-in-jp_md.md
[RFD 089]: 089-streaming-paragraph-rendering.md
[RFD 096]: 096-terminal-output-sanitization-for-untrusted-content.md
[RFD 154]: 154-markdown-colors-follow-the-terminal-by-default.md
[glamour]: https://github.com/charmbracelet/glamour
