//! Logical styling primitives for markdown elements.
//!
//! A [`Style`] names the attributes one element is drawn with, and a
//! [`MarkdownStyleSheet`] holds one per element the terminal renderer styles.
//! Every attribute is optional: a sheet passed to the formatter overrides only
//! what it sets, and the renderer's own defaults supply the rest.

use jp_term::ansi::AnsiState;

/// Logical terminal color: an ANSI 256-color palette index or 24-bit RGB.
///
/// Owned by `jp_md` so SGR escape construction stays inside the renderer crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// ANSI 256-color palette index (`0`–`255`).
    Ansi256(u8),
    /// 24-bit RGB color.
    Rgb {
        /// Red channel.
        r: u8,
        /// Green channel.
        g: u8,
        /// Blue channel.
        b: u8,
    },
}

impl Color {
    /// Return the SGR foreground parameter string (without `\x1b[` and `m`).
    #[must_use]
    pub fn fg_param(self) -> String {
        match self {
            Self::Ansi256(n) => format!("38;5;{n}"),
            Self::Rgb { r, g, b } => format!("38;2;{r};{g};{b}"),
        }
    }

    /// Return the SGR background parameter string (without `\x1b[` and `m`).
    #[must_use]
    pub fn bg_param(self) -> String {
        match self {
            Self::Ansi256(n) => format!("48;5;{n}"),
            Self::Rgb { r, g, b } => format!("48;2;{r};{g};{b}"),
        }
    }
}

/// How heavily text is drawn.
///
/// Bold and dim are one setting with three values, since a terminal closes both
/// with the same escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intensity {
    /// Neither bold nor dim, whatever the surrounding text is.
    Normal,
    /// Bold.
    Bold,
    /// Dim.
    Dim,
}

/// The attributes one markdown element is drawn with.
///
/// An attribute left at `None` keeps the value of the surrounding text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// Foreground color.
    pub fg: Option<Color>,
    /// Background color.
    pub bg: Option<Color>,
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
    /// Whether the style sets no attribute at all.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.fg.is_none()
            && self.bg.is_none()
            && self.intensity.is_none()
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
        if let Some(intensity) = self.intensity {
            state.bold = intensity == Intensity::Bold;
            state.dim = intensity == Intensity::Dim;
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
        if let Some(fg) = self.fg {
            state.foreground = Some(fg.fg_param());
        }
        if let Some(bg) = self.bg {
            state.background = Some(bg.bg_param());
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

/// Styles for a link.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkStyles {
    /// The link's label.
    pub text: Style,
    /// The link's destination, where it is shown apart from the label.
    pub url: Style,
}

/// Override stylesheet for markdown elements emitted by the terminal renderer.
///
/// The default sheet is empty, which leaves every element at the renderer's own
/// default for the display mode in use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownStyleSheet {
    /// Heading text, per level.
    pub heading: HeadingStyles,
    /// The `#` characters that open a heading, per level.
    pub heading_marker: HeadingStyles,
    /// The marker that opens a bullet list item.
    pub bullet_marker: Style,
    /// The number that opens an ordered list item.
    pub ordered_marker: Style,
    /// Inline code spans.
    pub inline_code: Style,
    /// Inline and display math spans (`$..$`, `$$..$$`).
    pub math: Style,
    /// The language label of a fenced code block shown without its fences.
    pub code_fence: Style,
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
            inline_code: self.inline_code.overlay(over.inline_code),
            math: self.math.overlay(over.math),
            code_fence: self.code_fence.overlay(over.code_fence),
            blockquote: BlockquoteStyles {
                marker: self.blockquote.marker.overlay(over.blockquote.marker),
                body: self.blockquote.body.overlay(over.blockquote.body),
            },
            link: LinkStyles {
                text: self.link.text.overlay(over.link.text),
                url: self.link.url.overlay(over.link.url),
            },
            thematic_break: self.thematic_break.overlay(over.thematic_break),
            strong: self.strong.overlay(over.strong),
            emph: self.emph.overlay(over.emph),
            underline: self.underline.overlay(over.underline),
            strikethrough: self.strikethrough.overlay(over.strikethrough),
        }
    }
}

#[cfg(test)]
#[path = "style_tests.rs"]
mod tests;
