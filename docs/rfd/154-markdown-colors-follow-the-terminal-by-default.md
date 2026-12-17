# RFD 154: Markdown Colors Follow the Terminal by Default

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-17
- **Extends**: [RFD 084]
- **Summary**: Markdown takes its colors from the terminal by default, and a
  theme is an explicit choice that colors every element.

## Summary

Terminal markdown takes its colors from the terminal by default: text colors use
the terminal's 16-color palette, and shaded areas tint the terminal's reported
background.
A theme applies only when the user names one.
A named theme colors every markdown element it defines, code blocks can specify
their own theme, and `style.markdown.elements.*` overrides both.

## Context

[RFD 084] gives terminal markdown a stylesheet with two sources of color.
Headings and links use the terminal's own palette entries, so they follow the
terminal's color scheme.
Code, inline code, and quoted text take their colors from the syntax theme named
by `style.markdown.theme`.

That key defaults to `auto`.
`auto` reads the terminal's reported foreground and background colors,
determines whether the terminal is light or dark, and selects
`style.markdown.theme_light` (`gruvbox-light`) or `style.markdown.theme_dark`
(`gruvbox-dark`).

- **The default is a guess.** `auto` tells light from dark, not which scheme the
  terminal has.
  Any terminal not using gruvbox displays code in gruvbox's colors, and a
  terminal that does not respond is treated as dark.
- **A named theme applies to only a few elements.** It recolors code, inline
  code, and quoted text, while prose, headings, and links stay unchanged.
- **One key colors two things.** A user who wants a rich theme for code blocks
  gets its colors on inline code and quoted text as well.
- **Three keys select one theme:** `theme`, `theme_light`, and `theme_dark`.

Shaded areas that JP draws itself already ignore the theme.
The reasoning background and table stripes tint the terminal's reported
background and are omitted when the terminal reports no background.

The bundled `ansi` theme highlights code using palette entries 1 through 6 and
sets no background.
Its colors follow the terminal's color scheme, including on output already
printed.

## Decision

### The default follows the terminal

With no theme named, three rules hold:

1. **Text colors use the terminal palette.** Headings and links keep the palette
   entries defined in [RFD 084], and code is highlighted with the `ansi` theme.
   Inline code and quoted text have no foreground color of their own.
2. **Shades tint the terminal's background.** The background of code blocks and
   inline code is the reported background blended 10% toward the reported
   foreground.
   Inline code is distinguished by this shade.
3. **No shade without a reported background.** When the terminal reports no
   background, a rendered code block keeps its fences, as [RFD 084] specifies
   for a theme without a background.
   Inline code shown as source is marked by its backticks.
   When rendered without a background, inline code has neither backticks nor a
   shade, so it falls back to yellow (palette entry 3).

JP never guesses a background color when the terminal does not report one.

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

A theme value is either a theme name or a table with `light` and `dark` keys.
A table selects a theme using the colors the terminal reports at startup, and
falls back to `ansi` when the terminal reports none.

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
- Any element not defined by the theme keeps its default from the three rules.
- Inline code also takes its background from the theme so its foreground and
  background remain readable together.
  A code block under a named theme takes its highlighting and its background
  from that theme.
- Markers, syntax characters, the reasoning background, and table stripes are
  not themed.
- A theme does not paint a background behind prose.

`text` is a new element under `style.markdown.elements`, supporting the style
keys from [RFD 084].
It is the root style: every other element is drawn on top of it, so at the top
level `inherit` resolves to `text`.

### Order of precedence

An element's style resolves through three layers, each overriding the previous
one attribute by attribute:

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
is treated as an unknown key.
A stored conversation drops the removed keys when its config is read, and their
values are not migrated to `code_block.theme`.
Nearly every stored value is a historical default (`gruvbox-dark`, later `auto`)
rather than an explicit user choice, and migrating it would pin a theme on
conversations that never requested one.

Removed keys in config deltas are dropped as well.
Until [RFD 141] removes config-file gap-filling, a delta can contain values
filled from config files during a turn rather than set explicitly by the user,
and no existing conversation is known to have set a theme explicitly.
Writing a migration in `jp_conversation::compat` is not warranted for these
keys.
A conversation that had an explicit theme displays code with the `ansi` theme
until the user sets it again with `--cfg
style.markdown.elements.code_block.theme=<name>`.

## Consequences

- **The default suits any terminal scheme**, including terminals that switch
  between light and dark.
- **No theme is stored unless one is set.** The new keys have no default, so a
  conversation created on one terminal takes the right colors on another.
- **A named theme has a visible effect**, and code blocks can be themed
  independently from prose.
- **Default highlighting has six colors.** A named code theme has more.
- **A terminal on its stock palette shows the stock colors.**
- **Output changes on upgrade**, for existing conversations too: code loses its
  gruvbox colors.
  This is a breaking change in the changelog.
- **A mismatched theme is hard to read.** Theme-colored text sits on the
  terminal's background.
  Because the user chose the theme explicitly, setting `text.fg = "default"`
  restores prose to the terminal's foreground color.
- **Themes differ in coverage.** A theme that defines few markdown colors leaves
  most elements at their defaults.
- **Headings share a color under a theme.**
- **Explicitly set conversation themes are dropped** and must be re-applied
  under the new key.
- **A theme value accepts two forms.** The schema, `--cfg` assignment, and
  config deltas must handle both a string and a table, matching
  `assistant.model.id`.
- **[RFD 084] is amended.** Its presets no longer derive inline code and quoted
  text colors from the syntax theme, and its theme selection keys are removed.
  [RFD 084] rejected mapping styles onto the syntax theme instead of a
  stylesheet (alternative C).
  Here the stylesheet stays, every element remains individually configurable,
  and the theme is one layer within it.

## Alternatives

- **Keep `auto` as the default.** It guesses a theme from light or dark and
  assumes dark when the terminal does not respond.
- **A palette of named roles per theme.** Earlier drafts gave every theme a
  16-role palette, let `fg` and `bg` name a role, and put styles in a crate
  shared with other frontends.
  The theme files JP loads already define colors for markdown, role names in
  config are a permanent contract, and no second frontend reads `style.*`.
  Future Work explains how chrome can use theme colors without a role palette.
- **A global `style.theme`.** Because a theme colors markdown only, moving it
  now is a breaking rename with no extra scope.
  `style.theme` can be added once a theme colors elements outside markdown, with
  `elements.theme` falling back to it when unset.
- **Keep `style.markdown.theme` as the code theme.** The name implies broader
  scope than code blocks, and historical defaults stored in existing
  conversations would continue to apply.
- **`style.code.theme`.** That key existed until March 2026, and conversations
  created before then still store its default.
  Reusing that name would reactivate those stored values.
- **A `theme` value for `fg` and `bg`.** This duplicates the meaning of an unset
  key.
  Its only use is resetting a color set by an earlier config layer.
  Config files cannot unset any key (T-247hyq5), and a color-specific keyword
  solves the problem for only one field type.
- **A default foreground color for inline code.** Coloring inline code yellow or
  green on top of its shade adds visual noise, since assistants put file names
  and identifiers in backticks throughout prose.
  Yellow is kept only for the fallback case where nothing else distinguishes
  inline code.
- **Paint the theme's background behind all output.** This makes any theme
  readable on any terminal, but turns JP's output into a solid block of a
  different color.
  It can be added as an opt-in later.

## Non-Goals

- **Color depth and `NO_COLOR`**: T-2473khk and T-2473p7v.
- **Color expressions in config values**: T-1zqptrr.
- **Whether display settings belong in a conversation's stored config**:
  T-23xf53e.

## Implementation Plan

### Phase 1: The default and the code theme

Tracked in T-2473khm.

- Add `code_block.theme` supporting both string and table values, and remove
  `style.markdown.theme`, `theme_light`, and `theme_dark`.
- Resolve an unset code theme to `ansi`, and resolve a table using the
  terminal's reported colors.
- Make inline code and quoted text ordinary elements with the defaults above.
- Shade code blocks and inline code from the terminal's reported background.

This phase can be merged on its own.

### Phase 2: The markdown theme

Tracked in T-2473p7w.

- Add `elements.theme` and the `text` element.
- Add the theme as the middle layer of the stylesheet.

This phase depends on Phase 1.

A theme picker in `jp init` is T-2473qkw.

## Future Work

Neither item is part of this decision, and neither requires changing it.

### Styling the CLI's chrome

T-247hyq6.
Role headers, tool call headers, timers, notices, and prompts are styled in
code, mostly with palette entries and bold or dim, so they already follow the
first rule.
Making them configurable reuses what markdown has:

- **The style of an element.** `Style` and its color and intensity values depend
  only on `jp_term`, and move there from `jp_md::style` when chrome becomes
  their second user.
- **The layers.** A chrome element resolves in the same order as a markdown
  element: default, then theme, then user overrides under
  `style.<section>.elements.*`.
- **The theme keys.** An unset `code_block.theme` follows `elements.theme`.
  A `style.theme` key above both extends that chain without breaking existing
  config files.

A theme file has no color for a tool name or a timer.
`gruvbox-dark` and `ansi` both define colors for function names, strings,
comments, and inserted and deleted lines, which chrome elements can reuse.

### Styling the syntax characters of one element

T-247hyq7.
Every marker is an element with a style of its own ([RFD 084]).
The syntax characters of spans (`**`, backticks, fences, the brackets of a link)
share one `delimiter` element.
Adding a per-element `delimiter` style that falls back to `delimiter` only
requires new optional keys.
A theme can then style markers and syntax characters in its layer, since some
theme files color markdown punctuation separately from the text it marks.

## References

- [RFD 084]: the stylesheet, presets, and display modes this decision amends.
- T-1xfj8xb: the investigation this decision came out of.
- [bat's 8-bit themes]: where the `ansi` theme comes from, and what it promises.

[RFD 084]: 084-markdown-display-modes-and-element-styling.md
[RFD 141]: 141-conversations-resolve-from-their-stored-config.md
[bat's 8-bit themes]: https://github.com/sharkdp/bat/blob/master/README.md#8-bit-themes
