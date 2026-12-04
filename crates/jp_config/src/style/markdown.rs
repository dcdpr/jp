//! Markdown rendering configuration.

pub mod elements;

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt, path},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt, partial_opts},
    style::markdown::elements::{ElementsConfig, PartialElementsConfig},
};

/// Controls how horizontal rules (`---`) are rendered in terminal output.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum HrStyle {
    /// Render the original markdown (`---`).
    Markdown,

    /// Render a continuous unicode horizontal line (`─`) spanning the full
    /// line width (based on `wrap_width`).
    #[default]
    Line,
}

impl HrStyle {
    /// Returns `true` if this is a line style.
    #[must_use]
    pub const fn is_line(&self) -> bool {
        matches!(self, Self::Line)
    }
}

/// Controls how markdown is shown in terminal output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum MarkdownDisplay {
    /// Show the markdown as written, with styling added to it.
    Source,

    /// Show the result of the markdown, in place of the markdown.
    #[default]
    Rendered,
}

/// Markdown rendering configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct MarkdownConfig {
    /// Maximum line width for wrapping paragraph text.
    ///
    /// Defaults to `80`.
    /// Set to `0` to disable wrapping entirely.
    ///
    /// This is a reading-comfort preference, so a wider output area does not
    /// widen it.
    /// A narrower one caps it: text is never wrapped past the columns
    /// available, since the terminal would then wrap it a second time.
    #[setting(default = 80)]
    pub wrap_width: usize,

    /// Upper bound on the visual width of a single table column.
    ///
    /// Defaults to `40`.
    /// Set to `0` to leave columns as wide as their content.
    ///
    /// Body cells exceeding their column's width are wrapped over multiple
    /// lines.
    /// A line continuing the row above is marked with `┆`, so a wrapped row
    /// reads as one row rather than several.
    /// A header cell is cut short with `…` rather than wrapped, so the line
    /// under the header stays directly beneath it, and a table shown as
    /// `source` survives being copied out of the terminal into a markdown
    /// document.
    /// A column can end up narrower than this: a table wider than the terminal
    /// has its widest columns narrowed until it fits, so the terminal does not
    /// break the rows apart.
    /// Columns never narrow below three characters, so `1` and `2` behave as
    /// `3`, and a table with more columns than fit at that minimum is rendered
    /// at the minimum and overflows the terminal.
    /// Tables in piped or redirected output are not fitted, since there is no
    /// width to fit them to — unless `--width` supplies one.
    #[setting(default = 40)]
    pub table_max_column_width: usize,

    /// Whether the continuation lines of a wrapped table row are marked with
    /// `┆`.
    ///
    /// Defaults to `true`.
    /// Set to `false` to draw every line of a row alike.
    ///
    /// A cell wrapped over several lines otherwise reads as several one-line
    /// rows, since nothing distinguishes the start of a row from the middle of
    /// one.
    /// In a `rendered` table, the `│` between columns becomes `┆` on a
    /// continuation line.
    /// In a table shown as `source`, only the `|` that opens the line does, so
    /// a table copied out of the terminal into a markdown document still splits
    /// into the right columns.
    #[setting(default = true)]
    pub table_continuation_edge: bool,

    /// Syntax highlighting theme for code blocks.
    ///
    /// Uses `bat` / `syntect` theme names (e.g. `"Monokai Extended"`,
    /// `"OneHalfDark"`, `"base16"`).
    #[setting(default = "gruvbox-dark")]
    pub theme: Option<String>,

    /// How horizontal rules are rendered in terminal output.
    ///
    /// - `markdown`: render the original CommonMark syntax (`---`).
    /// - `line`: render a continuous unicode horizontal line (`─`) spanning
    ///   `wrap_width`.
    #[setting(default)]
    pub hr_style: HrStyle,

    /// How markdown is shown.
    ///
    /// Defaults to `rendered`.
    ///
    /// - `rendered`: show the result of the markdown, in place of the markdown.
    ///   `**bold**` is shown as bold text, inline code as a colored span
    ///   without backticks, and a link as its underlined label followed by its
    ///   address.
    ///   A code block is shown on a shaded background: its first line holds the
    ///   language in place of the opening fence, and its last line is empty in
    ///   place of the closing fence.
    ///   List items open with `•`, quoted lines with `│`, and task items with
    ///   `☐` or `☑` in place of their bullet.
    ///   A table has a `│` between its columns and a line under its header.
    ///   A `#` heading is shown without its `#`; the levels below it keep a
    ///   dimmed `##`, `###`, and so on, to tell them apart.
    /// - `source`: show the markdown as written, with styling added to it.
    ///   Text copied from the terminal is still valid markdown.
    ///
    /// Code blocks and tables take the same number of lines in both.
    /// `style.markdown.elements` changes the look of one element at a time,
    /// including whether it is shown `rendered` or as `source`.
    ///
    /// Output without styling, such as piped or redirected output, is always
    /// shown as `source`, whatever is set here or in `elements`.
    /// Under a `theme` that has no background to offer for code, such as
    /// `ansi`, `rendered` keeps the fences of a code block and marks inline
    /// code by its color alone.
    #[setting(default)]
    pub display: MarkdownDisplay,

    /// How each markdown element looks: its colors and text attributes, and for
    /// some elements the characters it is written with.
    ///
    /// Every key is optional.
    /// One left unset keeps what `display` gives the element.
    ///
    /// ```toml
    /// # A red top-level heading.
    /// [style.markdown.elements.heading.h1]
    /// fg = "red"
    ///
    /// # `-` in front of list items.
    /// [style.markdown.elements.bullet_marker]
    /// text = "-"
    ///
    /// # Inline code between backticks.
    /// [style.markdown.elements.inline_code]
    /// display = "source"
    /// ```
    #[setting(nested)]
    pub elements: ElementsConfig,
}

impl AssignKeyValue for PartialMarkdownConfig {
    fn assign(&mut self, mut kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "wrap_width" => self.wrap_width = kv.try_some_number_or_from_str()?,
            "table_max_column_width" => {
                self.table_max_column_width = kv.try_some_number_or_from_str()?;
            }
            "table_continuation_edge" => {
                self.table_continuation_edge = kv.try_some_from_str()?;
            }
            "theme" => self.theme = kv.try_some_from_str()?,
            "hr_style" => self.hr_style = kv.try_some_from_str()?,
            "display" => self.display = kv.try_some_from_str()?,
            _ if kv.p("elements") => self.elements.assign(kv)?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialMarkdownConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            wrap_width: delta_opt(self.wrap_width.as_ref(), next.wrap_width),
            table_max_column_width: delta_opt(
                self.table_max_column_width.as_ref(),
                next.table_max_column_width,
            ),
            table_continuation_edge: delta_opt(
                self.table_continuation_edge.as_ref(),
                next.table_continuation_edge,
            ),
            theme: delta_opt(self.theme.as_ref(), next.theme),
            hr_style: delta_opt(self.hr_style.as_ref(), next.hr_style),
            display: delta_opt(self.display.as_ref(), next.display),
            elements: self.elements.delta(next.elements),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            wrap_width: delta_opt(self.wrap_width.as_ref(), next.wrap_width),
            table_max_column_width: delta_opt(
                self.table_max_column_width.as_ref(),
                next.table_max_column_width,
            ),
            table_continuation_edge: delta_opt(
                self.table_continuation_edge.as_ref(),
                next.table_continuation_edge,
            ),
            theme: delta_opt(self.theme.as_ref(), next.theme),
            hr_style: delta_opt(self.hr_style.as_ref(), next.hr_style),
            display: delta_opt(self.display.as_ref(), next.display),
            elements: self.elements.delta_with_unsets(
                next.elements,
                &path(prefix, "elements"),
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialMarkdownConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            wrap_width: self.wrap_width.or(defaults.wrap_width),
            table_max_column_width: self
                .table_max_column_width
                .or(defaults.table_max_column_width),
            table_continuation_edge: self
                .table_continuation_edge
                .or(defaults.table_continuation_edge),
            theme: self.theme.or(defaults.theme),
            hr_style: self.hr_style.or(defaults.hr_style),
            display: self.display.or(defaults.display),
            elements: self.elements.fill_from(defaults.elements),
        }
    }
}

impl ToPartial for MarkdownConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            wrap_width: partial_opt(&self.wrap_width, defaults.wrap_width),
            table_max_column_width: partial_opt(
                &self.table_max_column_width,
                defaults.table_max_column_width,
            ),
            table_continuation_edge: partial_opt(
                &self.table_continuation_edge,
                defaults.table_continuation_edge,
            ),
            theme: partial_opts(self.theme.as_ref(), defaults.theme),
            hr_style: partial_opt(&self.hr_style, defaults.hr_style),
            display: partial_opt(&self.display, defaults.display),
            elements: self.elements.to_partial(),
        }
    }
}
