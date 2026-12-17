# RFD D72: Markdown Colors Follow the Terminal by Default

- **Status**: Draft
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-17
- **Extends**: [RFD 084]
- **Summary**: Markdown takes its colors from the terminal by default, and a
  theme is an explicit choice that colors every element.

## Summary

Terminal markdown takes its colors from the terminal by default: a text color is
an entry of the terminal's 16-color palette, and a shaded area is a tint of the
background the terminal reports.
A theme applies only when the user names one.
A named theme colors every markdown element it defines, code blocks can name a
theme of their own, and `style.markdown.elements.*` overrides both.

## Context

[RFD 084] gives terminal markdown a stylesheet with two sources of color.
Headings and links use the terminal's own palette entries, so they follow the
terminal's color scheme.
Code, inline code, and quoted text take their colors from the syntax theme named
by `style.markdown.theme`.

That key defaults to `auto`.
`auto` reads the foreground and background the terminal reports, decides whether
the terminal is light or dark, and selects `style.markdown.theme_light`
(`gruvbox-light`) or `style.markdown.theme_dark` (`gruvbox-dark`).

- **The default is a guess.** `auto` tells light from dark, not which scheme the
  terminal has.
  A terminal set to any scheme but gruvbox shows code in gruvbox's colors, and a
  terminal that does not answer is treated as dark.
- **A named theme barely applies.** It recolors code, inline code, and quoted
  text.
  Prose, headings, and links stay as they are.
- **One key colors two things.** A user who wants a rich theme for code blocks
  gets its colors on inline code and quoted text as well.
- **Three keys select one theme.**

The shades JP draws itself already ignore the theme.
The reasoning background and table stripes are tints of the background the
terminal reports, and are left out when it reports none.

The `ansi` theme, bundled with the other syntax themes, colors code with palette
entries 1 to 6 and sets no background.
Its colors follow the terminal's scheme, on output already printed too.

## Decision

### The default follows the terminal

With no theme named, three rules hold:

1. **A text color is a palette entry.** Headings and links keep the entries [RFD
   084] gives them, and code is highlighted by the `ansi` theme.
   Inline code and quoted text have no color of their own.
2. **A shade is a tint of the terminal's background.** The background of a code
   block and of inline code is the reported background moved 10% toward the
   reported foreground.
   Inline code is marked by its shade.
3. **Without a reported background there is no shade.** A rendered code block
   keeps its fences, as [RFD 084] specifies for a theme without a background.
   Inline code shown as source is marked by its backticks.
   Rendered, it has neither, and is yellow (entry 3).

JP picks no color for a background it has not seen.

### Two theme keys

```toml
[style.markdown.elements]
theme = "gruvbox-dark"

[style.markdown.elements.code_block]
theme = { light = "gruvbox-light", dark = "gruvbox-dark" }
```

Both keys are unset by default.
`code_block.theme` follows `elements.theme` when unset.

| `elements.theme` | `code_block.theme` | Code blocks | Every other element |
| ---------------- | ------------------ | ----------- | ------------------- |
| unset            | unset              | `ansi`      | the three rules     |
| `T`              | unset              | `T`         | `T`                 |
| unset            | `C`                | `C`         | the three rules     |
| `T`              | `C`                | `C`         | `T`                 |

A theme value is a theme name, or a table of a `light` and a `dark` name.
A table selects by the colors the terminal reports when the run starts, and
selects `ansi` when it reports none.

`style.markdown.theme`, `style.markdown.theme_light`, and
`style.markdown.theme_dark` are removed.

### What a named theme colors

`elements.theme` sets the foreground of an element to the color the theme
defines for it:

| Element              | The theme's color for |
| -------------------- | --------------------- |
| `text`               | plain text            |
| `heading.h1` to `h6` | a heading             |
| `strong`, `emph`     | bold and italic text  |
| `inline_code`        | inline code           |
| `blockquote.body`    | quoted text           |
| `link.label`         | link text             |

- A theme defines one heading color, so all six levels share it.
- An element the theme does not define keeps what the three rules give it.
- Inline code takes its background from the theme as well, so its two colors
  stay readable together.
  A code block under a named theme takes its highlighting and its background
  from that theme.
- Markers, syntax characters, the reasoning background, and table stripes are
  not themed.
- A theme paints no background behind prose.

`text` is a new element under `style.markdown.elements`, with the style keys of
[RFD 084].
It is the root style: every other element is drawn on it, so outside any other
element, `inherit` resolves to `text`.

### Order of precedence

An element's style has three layers, each replacing the one before it one
attribute at a time:

1. The preset of its display mode ([RFD 084]), with the default colors above.
2. The named theme.
3. The user's `style.markdown.elements.*` keys.

<!-- end list -->

```toml
[style.markdown.elements]
theme = "gruvbox-dark"

# Bold text in the color of the text around it.
[style.markdown.elements.strong]
fg = "inherit"

# One heading level in a color of its own.
[style.markdown.elements.heading.h2]
fg = "cyan"
```

### Removed keys and stored conversations

A config file, `--cfg` argument, or `JP_CFG_*` variable that names a removed key
is handled as any unknown key is.
A stored conversation drops the removed keys when its config is read, and their
values are not carried over to `code_block.theme`.
Nearly every stored value is the default of its time (`gruvbox-dark`, later
`auto`), not a choice, and carrying it over would name a theme for conversations
that never asked for one.

Their values in config deltas are dropped too.
A delta can hold a value the fill from config files added on a turn, not only
one a user set, until [RFD 141] removes the fill, and no conversation is known
to have set a theme by hand.
A migration could carry a value over, as `jp_conversation::compat` does for
renamed keys; it is not worth writing for these keys.
A conversation that had a theme set by hand shows code in the `ansi` theme until
it is set again with `--cfg style.markdown.elements.code_block.theme=…`.

## Consequences

- **The default suits any terminal scheme**, including one that switches between
  light and dark.
- **No theme is stored unless one is set.** The new keys have no default, so a
  conversation created on one terminal takes the right colors on another.
- **A named theme visibly applies**, and code blocks can be themed apart from
  prose.
- **Default highlighting has six colors.** A named code theme has more.
- **A terminal on its stock palette shows the stock colors.**
- **Output changes on upgrade**, for existing conversations too: code loses its
  gruvbox colors.
  This is a breaking change in the changelog.
- **A theme that does not suit the terminal is hard to read.** Theme-colored
  text sits on the terminal's background.
  The user named the theme, and `text.fg = "default"` puts prose back in the
  terminal's color.
- **Themes differ in coverage.** One that defines few markdown colors leaves
  most elements at their defaults.
- **Headings share a color under a theme.**
- **A theme set on a conversation by hand is dropped**, and has to be set again
  under the new key.
- **A theme value has two shapes.** The schema, `--cfg` assignment, and config
  deltas handle a string and a table, as they do for `assistant.model.id`.
- **[RFD 084] is amended.** Its presets no longer derive the colors of inline
  code and quoted text from the syntax theme, and the keys it names for theme
  selection are gone.
  It rejected mapping styles onto the syntax theme in place of a stylesheet (its
  alternative C).
  Here the stylesheet stays, every element remains configurable on its own, and
  the theme is one layer in it.

## Alternatives

- **Keep `auto` as the default.** It guesses a theme from light or dark, and
  assumes dark without an answer.
- **A palette of named roles per theme.** Earlier drafts gave every theme a
  16-role palette, let `fg` and `bg` name a role, and put styles in a crate
  shared with other frontends.
  The theme files JP loads already define colors for markdown, role names in
  config are a permanent contract, and no second frontend reads `style.*`.
  Future Work says how chrome can take theme colors without one.
- **A global `style.theme`.** A theme colors markdown only, so the move is a
  rename that breaks config files.
  The key can be added once a theme colors something outside markdown, with
  `elements.theme` following it when unset.
- **Keep `style.markdown.theme` as the code theme.** The name reads wider than
  what it colors, and the values stored under it would keep applying.
- **`style.code.theme`.** That key existed until March 2026, and conversations
  created before then stored its default.
  A key of that name would read those values again.
- **A `theme` value for `fg` and `bg`.** It says what an unset key says.
  Its one use is undoing a color an earlier config layer set.
  No config file can do that for any key (T-247hyq5), and a keyword for colors
  fixes one field type.
- **A color for inline code.** Yellow or green on top of the shade.
  An assistant puts file names and identifiers in backticks throughout its
  prose, and a color on each of them makes a paragraph harder to read.
  The color is kept for the one case where nothing else marks inline code.
- **Paint the theme's background behind all output.** It makes any theme
  readable on any terminal, and turns JP's output into a block of another color.
  It can be an opt-in later.

## Non-Goals

- **Color depth and `NO_COLOR`**: T-2473khk and T-2473p7v.
- **Color expressions in config values**: T-1zqptrr.
- **Whether display settings belong in a conversation's stored config**:
  T-23xf53e.

## Implementation Plan

### Phase 1: The default and the code theme

Tracked in T-2473khm.

- Add `code_block.theme` with both value shapes, and remove
  `style.markdown.theme`, `theme_light`, and `theme_dark`.
- Resolve an unset code theme to `ansi`, and a table by the colors the terminal
  reports.
- Make inline code and quoted text ordinary elements with the defaults above.
- Shade code from the terminal's background.

This phase can be merged on its own.

### Phase 2: The markdown theme

Tracked in T-2473p7w.

- Add `elements.theme` and the `text` element.
- Add the theme as the middle layer of the stylesheet.

This phase depends on Phase 1.

A theme picker in `jp init` is T-2473qkw.

## Future Work

Neither item is part of this decision, and neither needs it changed.

### Styling the CLI's chrome

T-247hyq6.
Role headers, tool call headers, timers, notices, and prompts are styled in
code, mostly with palette entries and bold or dim, so they already follow the
first rule.
Making them configurable reuses what markdown has:

- **The style of an element.** `Style` and its color and intensity values depend
  only on `jp_term`, and move there from `jp_md::style` when chrome becomes
  their second user.
- **The layers.** A chrome element resolves as a markdown element does: its
  default, then a theme, then the user's keys, under
  `style.<section>.elements.*`.
- **The theme keys.** An unset `code_block.theme` follows `elements.theme`.
  A `style.theme` key above both extends that chain, and breaks no config file.

A theme file has no color for a tool name or a timer. gruvbox-dark and `ansi`
both have colors for a function name, a string, a comment, and inserted and
deleted lines, which chrome elements can take.

### Styling the syntax characters of one element

T-247hyq7.
Every marker is an element with a style of its own ([RFD 084]).
The syntax characters of spans (`**`, backticks, fences, the brackets of a link)
share one `delimiter` element.
A style for each, falling back to `delimiter`, is a set of new optional keys.
A theme can then set markers and syntax characters in its layer, since some
theme files color markdown punctuation apart from the text it marks.

## References

- [RFD 084]: the stylesheet, presets, and display modes this decision amends.
- T-1xfj8xb: the investigation this decision came out of.
- [bat's 8-bit themes]: where the `ansi` theme comes from, and what it promises.

[RFD 084]: ../084-markdown-display-modes-and-element-styling.md
[RFD 141]: ../141-conversations-resolve-from-their-stored-config.md
[bat's 8-bit themes]: https://github.com/sharkdp/bat/blob/master/README.md#8-bit-themes
