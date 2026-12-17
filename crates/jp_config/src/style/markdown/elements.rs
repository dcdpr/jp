//! Per-element styling for markdown output.
//!
//! Every element accepts foreground/background colors and text attributes.
//! Marker elements also accept custom text, and delimited elements can override
//! `style.markdown.display` individually (`rendered` or `source`).
//!
//! ```toml
//! # A red top-level heading.
//! [style.markdown.elements.heading.h1]
//! fg = "red"
//!
//! # A second-level heading without its default foreground color.
//! [style.markdown.elements.heading.h2]
//! fg = "inherit"
//!
//! # `-` in front of list items.
//! [style.markdown.elements.bullet_marker]
//! text = "-"
//!
//! # Syntax characters in the color of the text around them, not dim.
//! [style.markdown.elements.delimiter]
//! intensity = "inherit"
//! ```

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};

use super::MarkdownDisplay;
use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_at, path},
    fill::FillDefaults,
    partial::ToPartial,
    types::color::ElementColor,
};

/// Implement the config traits of an element config: assignment by key, the
/// delta between two partials, gap-filling, and the way back to a partial.
///
/// `leaves` are the config's optional values, each with the setter that parses
/// it.
/// `nested` are the element configs it holds.
macro_rules! element_config {
    (
        $config:ident, $partial:ident,
        leaves: [$($leaf:ident => $setter:ident),* $(,)?],
        nested: [$($nested:ident),* $(,)?] $(,)?
    ) => {
        impl AssignKeyValue for $partial {
            fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
                let key = kv.key_string();
                if key.is_empty() {
                    return kv.try_merge_object(self, unknown);
                }

                $(
                    if key == stringify!($leaf) {
                        self.$leaf = kv.$setter()?;
                        return Ok(());
                    }
                )*

                $(
                    let mut kv = kv;
                    if kv.p(stringify!($nested)) {
                        return self.$nested.assign(kv, unknown);
                    }
                )*

                missing_key(&kv, unknown)
            }
        }

        impl PartialConfigDelta for $partial {
            fn delta(&self, next: Self) -> Self {
                Self {
                    $($leaf: delta_opt(self.$leaf.as_ref(), next.$leaf),)*
                    $($nested: self.$nested.delta(next.$nested),)*
                }
            }

            fn delta_with_unsets(
                &self,
                next: Self,
                prefix: &str,
                unsets: &mut Vec<String>,
            ) -> Self {
                Self {
                    $($leaf: delta_opt_at(
                        &path(prefix, stringify!($leaf)),
                        self.$leaf.as_ref(),
                        next.$leaf,
                        unsets,
                    ),)*
                    $($nested: self.$nested.delta_with_unsets(
                        next.$nested,
                        &path(prefix, stringify!($nested)),
                        unsets,
                    ),)*
                }
            }
        }

        impl FillDefaults for $partial {
            fn fill_from(self, defaults: Self) -> Self {
                Self {
                    $($leaf: self.$leaf.or(defaults.$leaf),)*
                    $($nested: self.$nested.fill_from(defaults.$nested),)*
                }
            }
        }

        impl ToPartial for $config {
            fn to_partial(&self) -> Self::Partial {
                Self::Partial {
                    $($leaf: self.$leaf.clone(),)*
                    $($nested: self.$nested.to_partial(),)*
                }
            }
        }
    };
}

/// Font weight and intensity for text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum Intensity {
    /// Neither bold nor dim, even inside bold or dim text.
    Normal,

    /// Bold.
    Bold,

    /// Dim.
    Dim,

    /// Inherit the intensity of the surrounding text.
    Inherit,
}

/// Per-element styling overrides for markdown output.
///
/// ```toml
/// [style.markdown.elements.heading.h1]
/// fg = "red"
///
/// [style.markdown.elements.bullet_marker]
/// text = "-"
///
/// [style.markdown.elements.code_block]
/// display = "rendered"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct ElementsConfig {
    /// Heading text styles, per level (`h1` to `h6`).
    ///
    /// Headings are bold by default, and `h1` through `h3` are also magenta,
    /// cyan, and green.
    #[setting(nested)]
    pub heading: HeadingStylesConfig,

    /// Marker prefixes before headings, per level (`h1` to `h6`).
    ///
    /// Dim by default.
    /// `text` defaults to the `#` characters for each level.
    /// In `rendered` mode, `h1.text` defaults to `""` (omitted).
    #[setting(nested)]
    pub heading_marker: HeadingMarkersConfig,

    /// Marker prefix before bullet list items.
    ///
    /// Dim by default.
    /// `text` defaults to `-` in `source` mode, and `•` in `rendered` mode.
    #[setting(nested)]
    pub bullet_marker: MarkerStyleConfig,

    /// Number prefix before ordered list items.
    #[setting(nested)]
    pub ordered_marker: ElementStyleConfig,

    /// Checkbox markers for task list items (`checked` and `unchecked`).
    ///
    /// In `rendered` mode, `text` defaults to `☑` and `☐` and replaces the
    /// list bullet.
    /// In `source` mode, it defaults to `[x]` and `[ ]` after the bullet.
    #[setting(nested)]
    pub task_checkbox: TaskCheckboxConfig,

    /// Strong emphasis (`**text**`), bold by default.
    ///
    /// Keeps `**` delimiters in `source` mode.
    #[setting(nested)]
    pub strong: SpanStyleConfig,

    /// Emphasis (`*text*`), italic by default.
    ///
    /// Keeps `*` delimiters in `source` mode.
    #[setting(nested)]
    pub emph: SpanStyleConfig,

    /// Underlined text (`__text__`).
    ///
    /// Keeps `__` delimiters in `source` mode.
    #[setting(nested)]
    pub underline: SpanStyleConfig,

    /// Struck-through text (`~~text~~`).
    ///
    /// Keeps `~~` delimiters in `source` mode.
    #[setting(nested)]
    pub strikethrough: SpanStyleConfig,

    /// Inline code spans (`` `code` ``).
    ///
    /// Drawn on a shaded background, in the inline-code color of
    /// `style.markdown.theme`.
    /// Keeps its backticks in `source` mode, and is padded with a space on
    /// either side in `rendered` mode.
    #[setting(nested)]
    pub inline_code: SpanStyleConfig,

    /// Inline and display math (`$..$`, `$$..$$`).
    /// Unstyled unless configured here.
    #[setting(nested)]
    pub math: ElementStyleConfig,

    /// Code blocks.
    #[setting(nested)]
    pub code_block: CodeBlockStyleConfig,

    /// Blockquotes: the `marker` prefix on each line and the quoted `body`
    /// text.
    ///
    /// The marker is dim by default.
    /// `marker.text` defaults to `>` in `source` mode, and `│` in `rendered`
    /// mode.
    #[setting(nested)]
    pub blockquote: BlockquoteStyleConfig,

    /// Links.
    #[setting(nested)]
    pub link: LinkStyleConfig,

    /// Horizontal rules (`---`), dim by default.
    ///
    /// Rule characters are configured by `style.markdown.hr_style`.
    #[setting(nested)]
    pub thematic_break: ElementStyleConfig,

    /// Syntax delimiter characters in `source` mode: `**`, `*`, `~~`, `__`,
    /// backticks, code fences, and link brackets.
    ///
    /// Dim by default, applied on top of the surrounding text style.
    #[setting(nested)]
    pub delimiter: ElementStyleConfig,

    /// Tables.
    #[setting(nested)]
    pub table: TableStyleConfig,
}

// `heading_marker` comes ahead of `heading`: an environment key separates its
// segments with `_`, so `heading` would match `heading_marker_h2_text`.
element_config!(
    ElementsConfig, PartialElementsConfig,
    leaves: [],
    nested: [
        heading_marker,
        heading,
        bullet_marker,
        ordered_marker,
        task_checkbox,
        strong,
        emph,
        underline,
        strikethrough,
        inline_code,
        math,
        code_block,
        blockquote,
        link,
        thematic_break,
        delimiter,
        table,
    ],
);

/// Colors and text attributes for a markdown element.
///
/// Every key is optional.
/// Unset keys inherit the defaults for `style.markdown.display`.
/// Setting a color or intensity to `inherit` drops the mode default and
/// inherits from the surrounding text.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct ElementStyleConfig {
    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` uses the terminal's default text color, and `"inherit"` uses
    /// the color of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` uses the terminal's default background, and `"inherit"` uses
    /// the background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// Font weight and intensity.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither bold nor dim, even inside bold or dim text.
    /// - `inherit`: Inherit from surrounding text.
    pub intensity: Option<Intensity>,

    /// Whether the text is italic.
    pub italic: Option<bool>,

    /// Whether the text is underlined.
    pub underline: Option<bool>,

    /// Whether the text is struck through.
    pub strikethrough: Option<bool>,
}

element_config!(
    ElementStyleConfig, PartialElementStyleConfig,
    leaves: [
        fg => try_some_number_or_from_str,
        bg => try_some_number_or_from_str,
        intensity => try_some_from_str,
        italic => try_some_bool,
        underline => try_some_bool,
        strikethrough => try_some_bool,
    ],
    nested: [],
);

/// Marker text, colors, and attributes.
///
/// Every key is optional.
/// Unset keys inherit the defaults for `style.markdown.display`.
///
/// A marker with its own color or text attribute inherits only the background
/// of the surrounding text.
/// Set `fg` or `intensity` to `inherit` to inherit those as well.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct MarkerStyleConfig {
    /// Text to render for the marker.
    ///
    /// Set to `""` to omit the marker.
    /// A trailing space is added automatically, and control characters are
    /// stripped.
    pub text: Option<String>,

    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` uses the terminal's default text color, and `"inherit"` uses
    /// the color of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` uses the terminal's default background, and `"inherit"` uses
    /// the background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// Font weight and intensity.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither bold nor dim.
    /// - `inherit`: Inherit from surrounding text.
    pub intensity: Option<Intensity>,

    /// Whether the marker is italic.
    pub italic: Option<bool>,

    /// Whether the marker is underlined.
    pub underline: Option<bool>,

    /// Whether the marker is struck through.
    pub strikethrough: Option<bool>,
}

impl MarkerStyleConfig {
    /// The marker's colors and text attributes.
    #[must_use]
    pub const fn style(&self) -> ElementStyleConfig {
        ElementStyleConfig {
            fg: self.fg,
            bg: self.bg,
            intensity: self.intensity,
            italic: self.italic,
            underline: self.underline,
            strikethrough: self.strikethrough,
        }
    }
}

element_config!(
    MarkerStyleConfig, PartialMarkerStyleConfig,
    leaves: [
        text => try_some_string,
        fg => try_some_number_or_from_str,
        bg => try_some_number_or_from_str,
        intensity => try_some_from_str,
        italic => try_some_bool,
        underline => try_some_bool,
        strikethrough => try_some_bool,
    ],
    nested: [],
);

/// Display mode, colors, and text attributes for a delimited inline element.
///
/// Every key is optional.
/// Setting a color or intensity to `inherit` drops the mode default and
/// inherits from the surrounding text.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct SpanStyleConfig {
    /// Display mode for this element: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    /// Overriding `display` also adopts that mode's default colors and
    /// attributes.
    pub display: Option<MarkdownDisplay>,

    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` uses the terminal's default text color, and `"inherit"` uses
    /// the color of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` uses the terminal's default background, and `"inherit"` uses
    /// the background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// Font weight and intensity.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither bold nor dim, even inside bold or dim text.
    /// - `inherit`: Inherit from surrounding text.
    pub intensity: Option<Intensity>,

    /// Whether the text is italic.
    pub italic: Option<bool>,

    /// Whether the text is underlined.
    pub underline: Option<bool>,

    /// Whether the text is struck through.
    pub strikethrough: Option<bool>,
}

impl SpanStyleConfig {
    /// The element's colors and text attributes.
    #[must_use]
    pub const fn style(&self) -> ElementStyleConfig {
        ElementStyleConfig {
            fg: self.fg,
            bg: self.bg,
            intensity: self.intensity,
            italic: self.italic,
            underline: self.underline,
            strikethrough: self.strikethrough,
        }
    }
}

element_config!(
    SpanStyleConfig, PartialSpanStyleConfig,
    leaves: [
        display => try_some_from_str,
        fg => try_some_number_or_from_str,
        bg => try_some_number_or_from_str,
        intensity => try_some_from_str,
        italic => try_some_bool,
        underline => try_some_bool,
        strikethrough => try_some_bool,
    ],
    nested: [],
);

/// The colors and text attributes of heading text, per heading level.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct HeadingStylesConfig {
    /// Level 1 (`#`).
    #[setting(nested)]
    pub h1: ElementStyleConfig,

    /// Level 2 (`##`).
    #[setting(nested)]
    pub h2: ElementStyleConfig,

    /// Level 3 (`###`).
    #[setting(nested)]
    pub h3: ElementStyleConfig,

    /// Level 4 (`####`).
    #[setting(nested)]
    pub h4: ElementStyleConfig,

    /// Level 5 (`#####`).
    #[setting(nested)]
    pub h5: ElementStyleConfig,

    /// Level 6 (`######`).
    #[setting(nested)]
    pub h6: ElementStyleConfig,
}

element_config!(
    HeadingStylesConfig, PartialHeadingStylesConfig,
    leaves: [],
    nested: [h1, h2, h3, h4, h5, h6],
);

/// The marker in front of a heading, per heading level.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct HeadingMarkersConfig {
    /// Level 1 (`#`).
    #[setting(nested)]
    pub h1: MarkerStyleConfig,

    /// Level 2 (`##`).
    #[setting(nested)]
    pub h2: MarkerStyleConfig,

    /// Level 3 (`###`).
    #[setting(nested)]
    pub h3: MarkerStyleConfig,

    /// Level 4 (`####`).
    #[setting(nested)]
    pub h4: MarkerStyleConfig,

    /// Level 5 (`#####`).
    #[setting(nested)]
    pub h5: MarkerStyleConfig,

    /// Level 6 (`######`).
    #[setting(nested)]
    pub h6: MarkerStyleConfig,
}

element_config!(
    HeadingMarkersConfig, PartialHeadingMarkersConfig,
    leaves: [],
    nested: [h1, h2, h3, h4, h5, h6],
);

/// The checkbox of a task list item.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct TaskCheckboxConfig {
    /// The checkbox of an item that is checked.
    #[setting(nested)]
    pub checked: MarkerStyleConfig,

    /// The checkbox of an item that is not checked.
    #[setting(nested)]
    pub unchecked: MarkerStyleConfig,
}

element_config!(
    TaskCheckboxConfig, PartialTaskCheckboxConfig,
    leaves: [],
    nested: [checked, unchecked],
);

/// Styling for code blocks.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct CodeBlockStyleConfig {
    /// Display mode for code blocks: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: Display code on a shaded background, with a language label
    ///   on the top line and a blank bottom line.
    /// - `source`: Display code between its original markdown fences, without a
    ///   background.
    pub display: Option<MarkdownDisplay>,

    /// Background color for `rendered` code blocks.
    ///
    /// Defaults to a slightly shifted shade of the `style.markdown.theme`
    /// background so the block stands out on matching terminals.
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"black"`), or a hex RGB string (e.g. `"#3c3836"`).
    /// Setting `"default"` or `"inherit"` disables the background and falls
    /// back to fenced `source` display.
    pub bg: Option<ElementColor>,

    /// Style for the language of a code block: after the opening fence in
    /// `source` mode, and on the top line in `rendered` mode.
    ///
    /// Uses the inline-code color from `style.markdown.theme`, dim in
    /// `rendered` mode.
    #[setting(nested)]
    pub label: ElementStyleConfig,
}

element_config!(
    CodeBlockStyleConfig, PartialCodeBlockStyleConfig,
    leaves: [
        display => try_some_from_str,
        bg => try_some_number_or_from_str,
    ],
    nested: [label],
);

/// How quoted text looks.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct BlockquoteStyleConfig {
    /// The marker in front of every quoted line.
    #[setting(nested)]
    pub marker: MarkerStyleConfig,

    /// The quoted text.
    ///
    /// Its color defaults to the gutter color of `style.markdown.theme`.
    #[setting(nested)]
    pub body: ElementStyleConfig,
}

element_config!(
    BlockquoteStyleConfig, PartialBlockquoteStyleConfig,
    leaves: [],
    nested: [marker, body],
);

/// Whether link labels are clickable hyperlinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
pub enum Hyperlink {
    /// Labels are plain text.
    #[serde(rename = "off")]
    #[variant(value = "off")]
    Off,

    /// `osc8-safe` in a terminal known to support hyperlinks, `off` elsewhere.
    #[serde(rename = "auto")]
    #[variant(value = "auto")]
    Auto,

    /// Labels are hyperlinks, and the URL is omitted.
    #[serde(rename = "osc8")]
    #[variant(value = "osc8")]
    Osc8,

    /// Labels are hyperlinks, and the URL is shown after the label.
    #[serde(rename = "osc8-safe")]
    #[variant(value = "osc8-safe")]
    Osc8Safe,
}

/// Styling for links.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct LinkStyleConfig {
    /// Display mode for links: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: Show the label, followed by the URL in parentheses unless
    ///   the label matches the URL.
    /// - `source`: Show the raw markdown link (`[label](url)`).
    pub display: Option<MarkdownDisplay>,

    /// Whether link labels are clickable hyperlinks (OSC 8 escape sequences).
    ///
    /// Defaults to `auto`.
    ///
    /// - `off`: Labels are plain text.
    /// - `auto`: `osc8-safe` in a terminal known to support hyperlinks, such as
    ///   Ghostty, iTerm2, kitty, or WezTerm, and `off` elsewhere, including
    ///   inside tmux and screen.
    /// - `osc8-safe`: Labels are hyperlinks, and the URL is shown after the
    ///   label.
    /// - `osc8`: Labels are hyperlinks, and the URL is omitted.
    ///
    /// A link label can display a different URL than its target, so `osc8` is
    /// only safe in a terminal that previews the target URL before opening it.
    /// In `source` display the URL is always shown.
    /// Links without a URL scheme, such as relative paths, are shown as text
    /// with their URL.
    /// Links with any URL scheme (such as `https://` or `vscode://`) become
    /// hyperlinks, and the terminal decides which schemes it opens.
    /// Piped or redirected output never contains hyperlinks, regardless of this
    /// setting.
    pub hyperlink: Option<Hyperlink>,

    /// Style for the link label.
    ///
    /// Blue by default, and underlined when the label is a hyperlink.
    /// Set `underline = true` to underline every label, or `false` to underline
    /// none.
    #[setting(nested)]
    pub label: ElementStyleConfig,

    /// Style for the link URL (dim by default).
    #[setting(nested)]
    pub url: ElementStyleConfig,
}

element_config!(
    LinkStyleConfig, PartialLinkStyleConfig,
    leaves: [display => try_some_from_str, hyperlink => try_some_from_str],
    nested: [label, url],
);

/// Which tables have every second body row striped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum TableStripe {
    /// Every table.
    Always,

    /// A `source` table with a row wrapped over several lines.
    Auto,

    /// No table.
    Off,
}

/// Styling for tables.
///
/// ```toml
/// # Tell rows apart by the color of their borders instead of a background.
/// [style.markdown.elements.table]
/// stripe = "always"
/// stripe_bg = "inherit"
/// border = { fg = "blue" }
/// stripe_border = { fg = "cyan" }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct TableStyleConfig {
    /// Display mode for tables: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: Draw a bordered box around every cell and row.
    /// - `source`: Render a markdown table with `|` around every cell.
    ///
    /// A cell wraps at the same width in both modes.
    pub display: Option<MarkdownDisplay>,

    /// Table border characters, dim by default.
    #[setting(nested)]
    pub border: ElementStyleConfig,

    /// Table header text, bold by default.
    #[setting(nested)]
    pub header: ElementStyleConfig,

    /// Which tables draw every second row with `stripe_bg` and `stripe_border`,
    /// so a row wrapped over several lines reads as one row.
    ///
    /// Defaults to `auto`.
    ///
    /// - `always`: Every table.
    /// - `auto`: A `source` table with at least one row wrapped over several
    ///   lines.
    ///   A `rendered` table draws a line between its rows instead.
    /// - `off`: No table.
    ///
    /// Stripes change only colors and text attributes, so a table copied out of
    /// the terminal is the same markdown either way.
    pub stripe: Option<TableStripe>,

    /// Background color of a striped row, from its first border to its last.
    ///
    /// Defaults to a slightly lighter shade of the background the table sits
    /// on, or a slightly darker one on a light background.
    /// That background is the reasoning background inside reasoning, and the
    /// terminal's own background elsewhere.
    ///
    /// When that background is unknown (the terminal did not report its colors)
    /// or is one of the terminal's 16 basic colors, there is no color to shade,
    /// and on a terminal without 24-bit color the nearest 256-color entry to
    /// the shade can be the background itself.
    /// Striped rows then keep the background they sit on, and their border is
    /// drawn at normal intensity, against the dim border of the other rows,
    /// unless `stripe_border` is set.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"black"`), or a hex RGB string (e.g. `"#32302f"`).
    /// `"default"` uses the terminal's default background, and `"inherit"`
    /// keeps the background the table sits on, leaving `stripe_border` to tell
    /// the rows apart.
    pub stripe_bg: Option<ElementColor>,

    /// Border characters of a striped row, laid over `border`.
    ///
    /// Unset keys keep the value from `border`.
    /// When `stripe_bg` is unset and its default cannot be computed, a striped
    /// row's border is drawn at normal intensity unless a key is set here.
    #[setting(nested)]
    pub stripe_border: ElementStyleConfig,
}

element_config!(
    TableStyleConfig, PartialTableStyleConfig,
    leaves: [
        display => try_some_from_str,
        stripe => try_some_from_str,
        stripe_bg => try_some_number_or_from_str,
    ],
    nested: [border, header, stripe_border],
);

#[cfg(test)]
#[path = "elements_tests.rs"]
mod tests;
