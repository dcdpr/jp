//! How each markdown element looks in the terminal.
//!
//! Every element takes colors and text attributes.
//! Markers also take the text they are written as, and elements that markdown
//! writes between delimiters can be shown as `source` or `rendered` on their
//! own, whatever `style.markdown.display` says.
//!
//! ```toml
//! # A red top-level heading.
//! [style.markdown.elements.heading.h1]
//! fg = "red"
//!
//! # A second-level heading without the color it has by default.
//! [style.markdown.elements.heading.h2]
//! fg = "inherit"
//!
//! # `-` in front of list items.
//! [style.markdown.elements.bullet_marker]
//! text = "-"
//!
//! # Inline code between backticks.
//! [style.markdown.elements.inline_code]
//! display = "source"
//! ```

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};

use super::MarkdownDisplay;
use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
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
            fn assign(&mut self, kv: KvAssignment) -> AssignResult {
                let key = kv.key_string();
                if key.is_empty() {
                    return kv.try_merge_object(self);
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
                        return self.$nested.assign(kv);
                    }
                )*

                missing_key(&kv)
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

/// How heavily text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum Intensity {
    /// Neither bold nor dim, even inside text that is.
    Normal,

    /// Bold.
    Bold,

    /// Dim.
    Dim,

    /// As heavy as the surrounding text.
    Inherit,
}

/// How each markdown element looks in the terminal.
///
/// ```toml
/// [style.markdown.elements.heading.h1]
/// fg = "red"
///
/// [style.markdown.elements.bullet_marker]
/// text = "-"
///
/// [style.markdown.elements.inline_code]
/// display = "source"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct ElementsConfig {
    /// The text of a heading, per level: `h1` to `h6`.
    ///
    /// Headings are bold.
    /// Rendered, the first three levels are also magenta, cyan, and green.
    #[setting(nested)]
    pub heading: HeadingStylesConfig,

    /// The marker in front of a heading, per level: `h1` to `h6`.
    ///
    /// `text` defaults to the `#` characters of the heading's level.
    /// Rendered, the markers are dim and `h1.text` defaults to an empty string,
    /// which shows a top-level heading without a marker.
    #[setting(nested)]
    pub heading_marker: HeadingMarkersConfig,

    /// The marker in front of a bullet list item.
    ///
    /// `text` defaults to `•` when rendered, where the marker is dim, and to
    /// `-` as source.
    #[setting(nested)]
    pub bullet_marker: MarkerStyleConfig,

    /// The number in front of an ordered list item.
    #[setting(nested)]
    pub ordered_marker: ElementStyleConfig,

    /// The checkbox of a task list item: `checked` and `unchecked`.
    ///
    /// Rendered, `text` defaults to `☑` and `☐`, and the checkbox takes the
    /// place of the item's bullet.
    /// As source it defaults to the checkbox as written, `[x]` or `[ ]`, after
    /// the bullet.
    #[setting(nested)]
    pub task_checkbox: TaskCheckboxConfig,

    /// Strong emphasis (`**text**`), which is bold.
    ///
    /// Shown as `source`, it keeps its `**`.
    #[setting(nested)]
    pub strong: SpanStyleConfig,

    /// Emphasis (`*text*`), which is italic.
    ///
    /// Shown as `source`, it keeps its `*`.
    #[setting(nested)]
    pub emph: SpanStyleConfig,

    /// Underlined text (`__text__`).
    ///
    /// Shown as `source`, it keeps its `__`.
    #[setting(nested)]
    pub underline: SpanStyleConfig,

    /// Struck-through text (`~~text~~`).
    ///
    /// Shown as `source`, it keeps its `~~`.
    #[setting(nested)]
    pub strikethrough: SpanStyleConfig,

    /// Inline code (`` `code` ``).
    ///
    /// Rendered, it is a span on a background of its own, in the color
    /// `style.markdown.theme` gives code quoted in text.
    /// Shown as `source`, it keeps its backticks and takes the background of
    /// the theme.
    #[setting(nested)]
    pub inline_code: SpanStyleConfig,

    /// Inline and display math (`$..$`, `$$..$$`), which has no style of its
    /// own unless one is set here.
    #[setting(nested)]
    pub math: ElementStyleConfig,

    /// Code blocks.
    #[setting(nested)]
    pub code_block: CodeBlockStyleConfig,

    /// Quoted text: the `marker` in front of every quoted line, and the `body`
    /// of the quote.
    ///
    /// `marker.text` defaults to `│` when rendered, where the marker is dim,
    /// and to `>` as source.
    #[setting(nested)]
    pub blockquote: BlockquoteStyleConfig,

    /// Links.
    #[setting(nested)]
    pub link: LinkStyleConfig,

    /// Horizontal rules (`---`), which are dim when rendered.
    ///
    /// The characters of a rule are set by `style.markdown.hr_style`.
    #[setting(nested)]
    pub thematic_break: ElementStyleConfig,

    /// Tables.
    #[setting(nested)]
    pub table: TableStyleConfig,
}

element_config!(
    ElementsConfig, PartialElementsConfig,
    leaves: [],
    nested: [
        heading,
        heading_marker,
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
        table,
    ],
);

/// The colors and text attributes of a markdown element.
///
/// Every key is optional.
/// One left unset keeps what `style.markdown.display` gives the element.
/// A color or an intensity set to `inherit` drops what the display gives the
/// element, and takes that of the surrounding text.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct ElementStyleConfig {
    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` is the terminal's own text color, and `"inherit"` the color
    /// of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` is the terminal's own background, and `"inherit"` the
    /// background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// How heavily the text is drawn.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither, even inside text that is bold or dim.
    /// - `inherit`: As heavy as the surrounding text.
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

/// A marker: the text it is written as, and its colors and text attributes.
///
/// Every key is optional.
/// One left unset keeps what `style.markdown.display` gives the marker.
///
/// A marker with a color or a text attribute of its own takes only the
/// background of the text it sits in.
/// Set `fg` or `intensity` to `inherit` to take those from that text too.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct MarkerStyleConfig {
    /// The text the marker is written as.
    ///
    /// Set to an empty string to leave the marker out.
    /// The space between a marker and the text it opens is added for you, and
    /// control characters are dropped.
    pub text: Option<String>,

    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` is the terminal's own text color, and `"inherit"` the color
    /// of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` is the terminal's own background, and `"inherit"` the
    /// background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// How heavily the marker is drawn.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither.
    /// - `inherit`: As heavy as the surrounding text.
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

/// An element written between delimiters: how it is shown, and its colors and
/// text attributes.
///
/// Every key is optional.
/// A color or an intensity set to `inherit` drops what the display gives the
/// element, and takes that of the surrounding text.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct SpanStyleConfig {
    /// How the element is shown: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    /// An element shown differently from the rest also takes the colors and
    /// text attributes it has in that display.
    pub display: Option<MarkdownDisplay>,

    /// Foreground color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `220`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#fabd2f"`).
    /// `"default"` is the terminal's own text color, and `"inherit"` the color
    /// of the surrounding text.
    pub fg: Option<ElementColor>,

    /// Background color.
    ///
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"yellow"` or `"bright_yellow"`), or a hex RGB string (e.g.
    /// `"#3c3836"`).
    /// `"default"` is the terminal's own background, and `"inherit"` the
    /// background of the surrounding text.
    pub bg: Option<ElementColor>,

    /// How heavily the text is drawn.
    ///
    /// - `bold`: Bold.
    /// - `dim`: Dim.
    /// - `normal`: Neither, even inside text that is bold or dim.
    /// - `inherit`: As heavy as the surrounding text.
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

/// How code blocks look.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct CodeBlockStyleConfig {
    /// How a code block is shown: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: The code sits on a background, between a line that holds
    ///   its language and an empty line.
    /// - `source`: The code sits between its fences, without a background.
    pub display: Option<MarkdownDisplay>,

    /// The background of a code block that is shown `rendered`.
    ///
    /// If unset, it is the background of `style.markdown.theme`, lightened or
    /// darkened a little so that it shows on a terminal of the same color.
    /// Accepts an ANSI 256-color index (e.g. `236`), a named ANSI color (e.g.
    /// `"black"`), or a hex RGB string (e.g. `"#3c3836"`).
    /// With `"default"` or `"inherit"` the code block has no background of its
    /// own, and sits between its fences as it does shown as `source`.
    pub bg: Option<ElementColor>,

    /// The line that holds the language of a code block shown `rendered`.
    ///
    /// It is dim by default, in the color `style.markdown.theme` gives code
    /// quoted in text.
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

/// How links look.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct LinkStyleConfig {
    /// How a link is shown: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: The link's label, followed by its address in parentheses
    ///   unless the label is the address.
    /// - `source`: The link as written, `[label](address)`.
    pub display: Option<MarkdownDisplay>,

    /// The label of a link shown `rendered`, which is blue and underlined by
    /// default.
    #[setting(nested)]
    pub label: ElementStyleConfig,

    /// The address of a link shown `rendered`, which is dim by default.
    #[setting(nested)]
    pub url: ElementStyleConfig,
}

element_config!(
    LinkStyleConfig, PartialLinkStyleConfig,
    leaves: [display => try_some_from_str],
    nested: [label, url],
);

/// How tables look.
#[derive(Debug, Clone, PartialEq, Eq, Config)]
#[config(rename_all = "snake_case")]
pub struct TableStyleConfig {
    /// How a table is shown: `rendered` or `source`.
    ///
    /// If unset, follows `style.markdown.display`.
    ///
    /// - `rendered`: Columns are set apart by `│`, with a `─` line under the
    ///   header row.
    /// - `source`: A markdown table, with `|` around every cell.
    ///
    /// Both take the same number of lines.
    pub display: Option<MarkdownDisplay>,

    /// The lines of the table, which are dim when the table is `rendered`.
    #[setting(nested)]
    pub border: ElementStyleConfig,

    /// The text of the header row, which is bold when the table is `rendered`.
    #[setting(nested)]
    pub header: ElementStyleConfig,
}

element_config!(
    TableStyleConfig, PartialTableStyleConfig,
    leaves: [display => try_some_from_str],
    nested: [border, header],
);

#[cfg(test)]
#[path = "elements_tests.rs"]
mod tests;
