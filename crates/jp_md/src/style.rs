//! Logical styling primitives for markdown elements.
//!
//! A [`Style`] names the attributes one element is drawn with, and a
//! [`MarkdownStyleSheet`] holds one per element the terminal renderer styles.
//! Every attribute is optional: a sheet passed to the formatter overrides only
//! what it sets, and the renderer's own defaults supply the rest.

use jp_term::ansi::AnsiState;
pub use jp_term::color::Color;

/// The color a [`Style`] gives the foreground or the background.
///
/// A color left at `None` in a style is one the style does not set: laid over
/// another style, it keeps that style's color.
/// Every value here replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementColor {
    /// The color of the surrounding text.
    Inherit,
    /// The terminal's own color.
    Default,
    /// A color.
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

/// How heavily text is drawn.
///
/// Bold and dim are one setting, since a terminal closes both with the same
/// escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intensity {
    /// As heavy as the surrounding text.
    Inherit,
    /// Neither bold nor dim, whatever the surrounding text is.
    Normal,
    /// Bold.
    Bold,
    /// Dim.
    Dim,
}

/// The attributes one markdown element is drawn with.
///
/// An attribute left at `None` keeps the value of the surrounding text, and so
/// does a color or an intensity set to inherit.
/// The two differ when one style is laid over another: `None` keeps the other
/// style's value, and inherit replaces it.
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
        match self.intensity {
            Some(Intensity::Normal) => (state.bold, state.dim) = (false, false),
            Some(Intensity::Bold) => (state.bold, state.dim) = (true, false),
            Some(Intensity::Dim) => (state.bold, state.dim) = (false, true),
            Some(Intensity::Inherit) | None => {}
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
        match self.fg {
            Some(ElementColor::Color(color)) => state.foreground = Some(color.fg_param()),
            Some(ElementColor::Default) => state.foreground = None,
            Some(ElementColor::Inherit) | None => {}
        }
        match self.bg {
            Some(ElementColor::Color(color)) => state.background = Some(color.bg_param()),
            Some(ElementColor::Default) => state.background = None,
            Some(ElementColor::Inherit) | None => {}
        }
    }

    /// The escapes that open this style on unstyled text, and the ones that
    /// close it again.
    pub(crate) fn escapes(&self) -> (String, String) {
        let plain = AnsiState::default();
        let mut styled = AnsiState::default();
        self.apply(&mut styled);

        (plain.transition_to(&styled), styled.transition_to(&plain))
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

/// Styles for a table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableStyles {
    /// The lines between the columns and under the header.
    pub border: Style,
    /// The text of the header row.
    pub header: Style,
}

impl TableStyles {
    /// These styles with each one overlaid by its counterpart in `over`.
    #[must_use]
    pub fn overlay(self, over: Self) -> Self {
        Self {
            border: self.border.overlay(over.border),
            header: self.header.overlay(over.header),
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
