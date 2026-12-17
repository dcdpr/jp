//! Logical styling primitives for markdown elements.
//!
//! A [`Style`] names the attributes one element is drawn with, and a
//! [`MarkdownStyleSheet`] holds one per element the terminal renderer styles.
//! Every attribute is optional: a sheet passed to the formatter overrides only
//! what it sets, and the renderer's own defaults supply the rest.

use jp_term::ansi::AnsiState;
pub use jp_term::color::Color;

/// Foreground or background color for a [`Style`].
///
/// Distinct from `None` when overlaying styles: `None` leaves the base style's
/// color intact, whereas any [`ElementColor`] variant replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementColor {
    /// Inherit the color of the surrounding text.
    Inherit,
    /// Use the terminal's default color.
    Default,
    /// Use an explicit color.
    Color(Color),
}

impl ElementColor {
    /// The color this names, or `None` when it names the surrounding text's
    /// color or the terminal's own.
    #[must_use]
    pub const fn color(self) -> Option<Color> {
        match self {
            Self::Color(color) => Some(color),
            Self::Inherit | Self::Default => None,
        }
    }
}

impl From<Color> for ElementColor {
    fn from(color: Color) -> Self {
        Self::Color(color)
    }
}

/// Font weight and intensity.
///
/// Bold and dim are combined into one setting because SGR 22 disables both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intensity {
    /// Inherit the intensity of the surrounding text.
    Inherit,
    /// Neither bold nor dim, even inside bold or dim text.
    Normal,
    /// Bold.
    Bold,
    /// Dim.
    Dim,
}

impl Intensity {
    /// The `(bold, dim)` attributes this intensity sets, or `None` when it
    /// keeps those of the surrounding text.
    const fn bold_dim(self) -> Option<(bool, bool)> {
        match self {
            Self::Inherit => None,
            Self::Normal => Some((false, false)),
            Self::Bold => Some((true, false)),
            Self::Dim => Some((false, true)),
        }
    }
}

/// Visual attributes for a single markdown element.
///
/// `None` and `Inherit` both leave the surrounding text's attribute unchanged,
/// but differ during [`Style::overlay`]: `None` preserves the base style's
/// value, while `Inherit` clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// Foreground color.
    pub fg: Option<ElementColor>,
    /// Background color.
    pub bg: Option<ElementColor>,
    /// Bold, dim, or neither.
    pub intensity: Option<Intensity>,
    /// Italic on or off.
    pub italic: Option<bool>,
    /// Underline on or off.
    pub underline: Option<bool>,
    /// Strikethrough on or off.
    pub strikethrough: Option<bool>,
}

impl Style {
    /// Whether the style changes no attribute of the surrounding text.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        matches!(self.fg, None | Some(ElementColor::Inherit))
            && matches!(self.bg, None | Some(ElementColor::Inherit))
            && matches!(self.intensity, None | Some(Intensity::Inherit))
            && self.italic.is_none()
            && self.underline.is_none()
            && self.strikethrough.is_none()
    }

    /// This style with every attribute `over` sets replaced by `over`'s value.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            fg: over.fg.or(self.fg),
            bg: over.bg.or(self.bg),
            intensity: over.intensity.or(self.intensity),
            italic: over.italic.or(self.italic),
            underline: over.underline.or(self.underline),
            strikethrough: over.strikethrough.or(self.strikethrough),
        }
    }

    /// Set the attributes this style names on `state`, leaving the rest.
    pub(crate) fn apply(&self, state: &mut AnsiState) {
        if let Some((bold, dim)) = self.intensity.and_then(Intensity::bold_dim) {
            (state.bold, state.dim) = (bold, dim);
        }
        if let Some(italic) = self.italic {
            state.italic = italic;
        }
        if let Some(underline) = self.underline {
            state.underline = underline;
        }
        if let Some(strikethrough) = self.strikethrough {
            state.strikethrough = strikethrough;
        }
        apply_color(&mut state.foreground, self.fg, Color::fg_param);
        apply_color(&mut state.background, self.bg, Color::bg_param);
    }

    /// Return `(open, close)` SGR escape sequences to apply this style on top
    /// of `base` and restore `base` afterward.
    ///
    /// Setting a color to [`ElementColor::Default`] resets that channel from
    /// whatever color `base` has.
    pub(crate) fn escapes_from(&self, base: &AnsiState) -> (String, String) {
        let mut styled = base.clone();
        self.apply(&mut styled);

        (base.transition_to(&styled), styled.transition_to(base))
    }

    /// Wrap `text` in the SGR escapes for this style relative to `base`.
    pub(crate) fn wrap(&self, text: &str, base: &AnsiState) -> String {
        let (open, close) = self.escapes_from(base);
        format!("{open}{text}{close}")
    }
}

/// Set one color `channel` of an [`AnsiState`] to what `color` names, where
/// `param` gives the SGR parameter of a color on that channel.
///
/// `Inherit` and `None` leave the channel as it is.
fn apply_color(
    channel: &mut Option<String>,
    color: Option<ElementColor>,
    param: fn(Color) -> String,
) {
    match color {
        Some(ElementColor::Color(color)) => *channel = Some(param(color)),
        Some(ElementColor::Default) => *channel = None,
        Some(ElementColor::Inherit) | None => {}
    }
}

/// One style per heading level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadingStyles {
    /// Level 1 (`#`).
    pub h1: Style,
    /// Level 2 (`##`).
    pub h2: Style,
    /// Level 3 (`###`).
    pub h3: Style,
    /// Level 4 (`####`).
    pub h4: Style,
    /// Level 5 (`#####`).
    pub h5: Style,
    /// Level 6 (`######`).
    pub h6: Style,
}

impl HeadingStyles {
    /// The same style at every level.
    #[must_use]
    pub const fn all(style: Style) -> Self {
        Self {
            h1: style,
            h2: style,
            h3: style,
            h4: style,
            h5: style,
            h6: style,
        }
    }

    /// The style for a heading of `level`, where anything outside `1..=6` is
    /// treated as level 6.
    #[must_use]
    pub const fn for_level(&self, level: u8) -> Style {
        match level {
            1 => self.h1,
            2 => self.h2,
            3 => self.h3,
            4 => self.h4,
            5 => self.h5,
            _ => self.h6,
        }
    }

    /// These styles with each level overlaid by the same level of `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            h1: self.h1.overlay(over.h1),
            h2: self.h2.overlay(over.h2),
            h3: self.h3.overlay(over.h3),
            h4: self.h4.overlay(over.h4),
            h5: self.h5.overlay(over.h5),
            h6: self.h6.overlay(over.h6),
        }
    }
}

/// Styles for a task list item's checkbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCheckboxStyles {
    /// The checkbox of a checked item.
    pub checked: Style,
    /// The checkbox of an unchecked item.
    pub unchecked: Style,
}

impl TaskCheckboxStyles {
    /// These styles with each one overlaid by its counterpart in `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            checked: self.checked.overlay(over.checked),
            unchecked: self.unchecked.overlay(over.unchecked),
        }
    }
}

/// Styles for a code block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeBlockStyles {
    /// The background a code block shown without its fences sits on.
    ///
    /// Without a color here, the code block keeps its fences.
    pub background: Option<ElementColor>,
    /// The line that names the language of a code block shown without its
    /// fences.
    pub label: Style,
}

impl CodeBlockStyles {
    /// These styles with each attribute `over` sets replaced by `over`'s value.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            background: over.background.or(self.background),
            label: self.label.overlay(over.label),
        }
    }
}

/// Styles for a blockquote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockquoteStyles {
    /// The marker that opens every quoted line.
    ///
    /// When empty, the marker is drawn like the quoted text.
    pub marker: Style,
    /// The quoted text.
    pub body: Style,
}

impl BlockquoteStyles {
    /// These styles with each one overlaid by its counterpart in `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            marker: self.marker.overlay(over.marker),
            body: self.body.overlay(over.body),
        }
    }
}

/// Styles for a link.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkStyles {
    /// The link's label.
    pub label: Style,
    /// The link's destination, where it is shown apart from the label.
    pub url: Style,
}

impl LinkStyles {
    /// These styles with each one overlaid by its counterpart in `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            label: self.label.overlay(over.label),
            url: self.url.overlay(over.url),
        }
    }
}

/// Which tables have every second body row striped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stripe {
    /// Every table.
    Always,

    /// A markdown table with a body row wrapped over several lines.
    ///
    /// A box draws a line between its rows, so it is never striped.
    Auto,

    /// No table.
    Off,
}

/// Styles for a table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableStyles {
    /// The lines between the columns and under the header.
    pub border: Style,
    /// The text of the header row.
    pub header: Style,
    /// Which tables are striped.
    ///
    /// `None` stripes no table.
    pub stripe: Option<Stripe>,
    /// The background of a striped row: its cells, their padding, and its
    /// border.
    ///
    /// `None` shades the background the table sits on, or else the terminal's
    /// own background, 5% lighter on a dark background and 5% darker on a light
    /// one.
    /// When no shade can be computed, the row keeps that background and its
    /// border is drawn at normal intensity, unless `stripe_border` is set.
    pub stripe_background: Option<ElementColor>,
    /// The border of a striped row, laid over `border`.
    pub stripe_border: Style,
}

impl TableStyles {
    /// These styles with each one overlaid by its counterpart in `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            border: self.border.overlay(over.border),
            header: self.header.overlay(over.header),
            stripe: over.stripe.or(self.stripe),
            stripe_background: over.stripe_background.or(self.stripe_background),
            stripe_border: self.stripe_border.overlay(over.stripe_border),
        }
    }
}

/// Override stylesheet for markdown elements emitted by the terminal renderer.
///
/// The default sheet is empty, which leaves every element at the renderer's own
/// default for the display mode in use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownStyleSheet {
    /// Heading text, per level.
    pub heading: HeadingStyles,
    /// The marker that opens a heading, per level.
    pub heading_marker: HeadingStyles,
    /// The marker that opens a bullet list item.
    pub bullet_marker: Style,
    /// The number that opens an ordered list item.
    pub ordered_marker: Style,
    /// The checkbox of a task list item.
    pub task_checkbox: TaskCheckboxStyles,
    /// Inline code spans.
    pub inline_code: Style,
    /// Inline and display math spans (`$..$`, `$$..$$`).
    pub math: Style,
    /// Code blocks.
    pub code_block: CodeBlockStyles,
    /// Blockquotes.
    pub blockquote: BlockquoteStyles,
    /// Links.
    pub link: LinkStyles,
    /// Horizontal rules.
    pub thematic_break: Style,
    /// Syntax delimiter characters in `source` mode (`**`, `*`, `~~`, `__`,
    /// backticks, code fences, and link brackets).
    pub delimiter: Style,
    /// Strong emphasis (`**text**`).
    pub strong: Style,
    /// Emphasis (`*text*`).
    pub emph: Style,
    /// Underlined text (`__text__`).
    pub underline: Style,
    /// Struck-through text (`~~text~~`).
    pub strikethrough: Style,
    /// Tables.
    pub table: TableStyles,
}

impl MarkdownStyleSheet {
    /// This sheet with every attribute `over` sets replaced by `over`'s value.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            heading: self.heading.overlay(over.heading),
            heading_marker: self.heading_marker.overlay(over.heading_marker),
            bullet_marker: self.bullet_marker.overlay(over.bullet_marker),
            ordered_marker: self.ordered_marker.overlay(over.ordered_marker),
            task_checkbox: self.task_checkbox.overlay(over.task_checkbox),
            inline_code: self.inline_code.overlay(over.inline_code),
            math: self.math.overlay(over.math),
            code_block: self.code_block.overlay(over.code_block),
            blockquote: self.blockquote.overlay(over.blockquote),
            link: self.link.overlay(over.link),
            thematic_break: self.thematic_break.overlay(over.thematic_break),
            delimiter: self.delimiter.overlay(over.delimiter),
            strong: self.strong.overlay(over.strong),
            emph: self.emph.overlay(over.emph),
            underline: self.underline.overlay(over.underline),
            strikethrough: self.strikethrough.overlay(over.strikethrough),
            table: self.table.overlay(over.table),
        }
    }
}

#[cfg(test)]
#[path = "style_tests.rs"]
mod tests;
