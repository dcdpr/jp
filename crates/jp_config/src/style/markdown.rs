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
    /// Show the raw markdown syntax with terminal styling applied.
    #[default]
    Source,

    /// Render markdown syntax into formatted terminal output.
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
    /// Cells exceeding their column's width are wrapped over multiple lines.
    /// In a table shown as `source`, a header cell is truncated with `…`
    /// instead, so the line under the header stays directly beneath it and the
    /// table survives being copied out of the terminal into a markdown
    /// document.
    /// A column can end up narrower than this: a table wider than the terminal
    /// has its widest columns narrowed until it fits, so the terminal does not
    /// break the rows apart.
    /// Columns never narrow below three characters, so `1` and `2` behave as
    /// `3`, and a table with more columns than fit at that minimum is rendered
    /// at the minimum and overflows the terminal.
    /// Tables in piped or redirected output are not fitted, since there is no
    /// width to fit them to, unless `--width` supplies one.
    #[setting(default = 40)]
    pub table_max_column_width: usize,

    /// Whether wrapped rows in `source` tables mark continuation lines with
    /// `┆` instead of `|`.
    ///
    /// Defaults to `true`.
    /// Set to `false` to draw every line of a row alike.
    ///
    /// A cell wrapped over several lines otherwise reads as several one-line
    /// rows, since nothing distinguishes the start of a row from the middle of
    /// one.
    /// Only the opening `|` changes, so a table copied out of the terminal into
    /// a markdown document still splits into the right columns.
    /// Rendered tables draw horizontal borders between rows and do not use
    /// continuation markers.
    #[setting(default = true)]
    pub table_continuation_edge: bool,

    /// Syntax highlighting theme for code.
    ///
    /// Defaults to `auto`, which selects `style.markdown.theme_light` on a
    /// light terminal and `style.markdown.theme_dark` on a dark terminal (or
    /// when terminal colors cannot be detected).
    ///
    /// Set to any `bat` / `syntect` theme name (such as `"Monokai Extended"`,
    /// `"OneHalfDark"`, or `"base16"`) to use that theme regardless of the
    /// terminal's color scheme.
    /// Run `jp config show --themes` to list available themes.
    #[setting(default = "auto")]
    pub theme: Option<String>,

    /// Syntax highlighting theme used on light terminals when
    /// `style.markdown.theme` is `auto`.
    ///
    /// Defaults to `gruvbox-light`.
    #[setting(default = "gruvbox-light")]
    pub theme_light: String,

    /// Syntax highlighting theme used on dark terminals (or when terminal
    /// colors cannot be detected) when `style.markdown.theme` is `auto`.
    ///
    /// Defaults to `gruvbox-dark`.
    #[setting(default = "gruvbox-dark")]
    pub theme_dark: String,

    /// How horizontal rules are rendered in terminal output.
    ///
    /// - `markdown`: render the original CommonMark syntax (`---`).
    /// - `line`: render a continuous unicode horizontal line (`─`) spanning
    ///   `wrap_width`.
    #[setting(default)]
    pub hr_style: HrStyle,

    /// How markdown is displayed in terminal output.
    ///
    /// Defaults to `source`.
    ///
    /// - `source`: Show the markdown as written, with terminal styling applied,
    ///   so text copied out of the terminal is still valid markdown.
    ///   Headings are colored, and syntax characters such as `**`, backticks,
    ///   and fences are dim.
    /// - `rendered`: Show the formatted result in place of the syntax.
    ///   `**bold**` renders as bold text, inline code as a shaded span without
    ///   backticks, and links as an underlined label followed by the URL.
    ///   Code blocks render on a shaded background, with the language name in
    ///   place of the opening fence and a blank line in place of the closing
    ///   fence.
    ///   List items use `•`, blockquotes use `│`, and task items use `☐` or
    ///   `☑` in place of the list bullet.
    ///   Tables are drawn as a box, with a line around every cell.
    ///   Level-1 headings omit `#`; lower levels keep dimmed `##`, `###`, and
    ///   so on to distinguish heading depth.
    ///
    /// Code blocks occupy the same number of lines in both modes.
    /// Use `style.markdown.elements` to override individual elements, including
    /// their `display` mode.
    ///
    /// Unstyled output (such as piped or redirected output) always uses
    /// `source`, regardless of this setting or `style.markdown.elements`.
    /// When `style.markdown.theme` does not define a background color (such as
    /// `ansi`), `rendered` mode keeps code block fences and styles inline code
    /// using foreground color only.
    #[setting(default)]
    pub display: MarkdownDisplay,

    /// Per-element styling overrides for markdown output.
    ///
    /// Every key is optional.
    /// Unset keys inherit the defaults for `style.markdown.display`.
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
    /// # Code blocks on a shaded background, without their fences.
    /// [style.markdown.elements.code_block]
    /// display = "rendered"
    /// ```
    #[setting(nested)]
    pub elements: ElementsConfig,
}

impl AssignKeyValue for PartialMarkdownConfig {
    // qual:allow(complexity, max_cyclomatic=11) reason: "flat match mapping each config key to its field"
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
            "theme_light" => self.theme_light = kv.try_some_from_str()?,
            "theme_dark" => self.theme_dark = kv.try_some_from_str()?,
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
            theme_light: delta_opt(self.theme_light.as_ref(), next.theme_light),
            theme_dark: delta_opt(self.theme_dark.as_ref(), next.theme_dark),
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
            theme_light: delta_opt(self.theme_light.as_ref(), next.theme_light),
            theme_dark: delta_opt(self.theme_dark.as_ref(), next.theme_dark),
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
            theme_light: self.theme_light.or(defaults.theme_light),
            theme_dark: self.theme_dark.or(defaults.theme_dark),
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
            theme_light: partial_opt(&self.theme_light, defaults.theme_light),
            theme_dark: partial_opt(&self.theme_dark, defaults.theme_dark),
            hr_style: partial_opt(&self.hr_style, defaults.hr_style),
            display: partial_opt(&self.display, defaults.display),
            elements: self.elements.to_partial(),
        }
    }
}
