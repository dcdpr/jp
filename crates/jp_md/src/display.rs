//! Which characters markdown elements are written with in terminal output.
//!
//! A [`DisplayMode`] chooses them for every element at once, and
//! [`DisplayOverrides`] changes that choice one element at a time.
//! [`Markup`] is what the two add up to, and what the renderer reads.

/// Controls how markdown is shown in terminal output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// Write the markdown as source, styled: `**bold**` keeps its asterisks,
    /// inline code its backticks, a code block its fences.
    /// The output can be read back as markdown.
    #[default]
    Source,

    /// Write the result of the markdown in place of the markdown: bold text
    /// without asterisks, inline code as a colored span, a code block on a
    /// shaded background.
    /// A code block keeps the line of each fence: the first holds the language
    /// and the last is empty.
    /// List items open with `•`, quoted lines with `│`, and task items with a
    /// `☐` or `☑` in place of their bullet.
    /// A table is drawn with lines between its columns and under its header.
    /// Headings below the first level keep their `#`s.
    Rendered,
}

impl DisplayMode {
    /// Whether this is [`DisplayMode::Source`].
    #[must_use]
    pub const fn is_source(self) -> bool {
        matches!(self, Self::Source)
    }
}

/// The marker that opens a heading, for each heading level.
///
/// A marker is written without the space that follows it.
/// An empty marker writes the heading without one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadingMarkers {
    /// Level 1.
    pub h1: Option<String>,
    /// Level 2.
    pub h2: Option<String>,
    /// Level 3.
    pub h3: Option<String>,
    /// Level 4.
    pub h4: Option<String>,
    /// Level 5.
    pub h5: Option<String>,
    /// Level 6.
    pub h6: Option<String>,
}

/// Changes to what a [`DisplayMode`] chooses, one element at a time.
///
/// A field left at `None` keeps the display mode's choice.
/// A marker is written without the space that follows it, and control
/// characters in it are dropped.
/// An empty marker leaves the marker out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayOverrides {
    /// The marker that opens a heading, per level.
    pub heading_marker: HeadingMarkers,
    /// The marker that opens a bullet list item.
    pub bullet_marker: Option<String>,
    /// The marker that opens every quoted line.
    pub quote_marker: Option<String>,
    /// The checkbox of a task list item that is checked.
    pub checked: Option<String>,
    /// The checkbox of a task list item that is not checked.
    pub unchecked: Option<String>,
    /// How strong emphasis is shown: as source it keeps its `**`.
    pub strong: Option<DisplayMode>,
    /// How emphasis is shown: as source it keeps its `*`.
    pub emph: Option<DisplayMode>,
    /// How underlined text is shown: as source it keeps its `__`.
    pub underline: Option<DisplayMode>,
    /// How struck-through text is shown: as source it keeps its `~~`.
    pub strikethrough: Option<DisplayMode>,
    /// How inline code is shown: as source it keeps its backticks.
    pub inline_code: Option<DisplayMode>,
    /// How a code block is shown: as source it keeps its fences.
    pub code_block: Option<DisplayMode>,
    /// How a link is shown: as source it is written `[label](address)`.
    pub link: Option<DisplayMode>,
    /// How a table is shown: as source it is a markdown table.
    pub table: Option<DisplayMode>,
}

/// The characters every markdown element is written with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Markup {
    /// The display mode the rest was chosen by.
    ///
    /// Elements without a field of their own follow it.
    pub mode: DisplayMode,
    /// The marker that opens a heading, by level, level 1 first.
    pub heading_markers: [String; 6],
    /// The marker that opens a bullet list item.
    pub bullet_marker: String,
    /// The marker that opens every quoted line.
    pub quote_marker: String,
    /// The checkbox of a checked task item.
    /// `None` writes the checkbox as it is in the source.
    pub checked: Option<String>,
    /// The checkbox of an unchecked task item.
    /// `None` writes the checkbox as it is in the source.
    pub unchecked: Option<String>,
    /// Whether the checkbox of a task item in a bullet list is written in place
    /// of the bullet.
    pub checkbox_replaces_bullet: bool,
    /// How strong emphasis is shown.
    pub strong: DisplayMode,
    /// How emphasis is shown.
    pub emph: DisplayMode,
    /// How underlined text is shown.
    pub underline: DisplayMode,
    /// How struck-through text is shown.
    pub strikethrough: DisplayMode,
    /// How inline code is shown.
    pub inline_code: DisplayMode,
    /// How a code block is shown.
    pub code_block: DisplayMode,
    /// How a link is shown.
    pub link: DisplayMode,
    /// How a table is shown.
    pub table: DisplayMode,
}

impl Markup {
    /// What `mode` chooses for every element, with `overrides` on top.
    pub(crate) fn resolve(mode: DisplayMode, overrides: &DisplayOverrides) -> Self {
        let rendered = !mode.is_source();
        let marker = |text: &Option<String>, default: &str| {
            text.as_deref().map_or_else(|| default.to_owned(), clean)
        };
        let heading = |level: usize, text: &Option<String>| {
            // Rendered, a top-level heading is told apart by its style alone.
            // The levels below it keep their marker: their styles do not tell
            // every one of them from the next.
            let default = if rendered && level == 1 {
                String::new()
            } else {
                "#".repeat(level)
            };
            marker(text, &default)
        };
        let checkbox = |text: &Option<String>, default: &str| {
            text.as_deref()
                .map(clean)
                .or_else(|| rendered.then(|| default.to_owned()))
        };

        let markers = &overrides.heading_marker;
        Self {
            mode,
            heading_markers: [
                heading(1, &markers.h1),
                heading(2, &markers.h2),
                heading(3, &markers.h3),
                heading(4, &markers.h4),
                heading(5, &markers.h5),
                heading(6, &markers.h6),
            ],
            bullet_marker: marker(&overrides.bullet_marker, if rendered { "•" } else { "-" }),
            quote_marker: marker(&overrides.quote_marker, if rendered { "│" } else { ">" }),
            checked: checkbox(&overrides.checked, "☑"),
            unchecked: checkbox(&overrides.unchecked, "☐"),
            checkbox_replaces_bullet: rendered,
            strong: overrides.strong.unwrap_or(mode),
            emph: overrides.emph.unwrap_or(mode),
            underline: overrides.underline.unwrap_or(mode),
            strikethrough: overrides.strikethrough.unwrap_or(mode),
            inline_code: overrides.inline_code.unwrap_or(mode),
            code_block: overrides.code_block.unwrap_or(mode),
            link: overrides.link.unwrap_or(mode),
            table: overrides.table.unwrap_or(mode),
        }
    }

    /// The marker that opens a heading of `level`, where anything outside
    /// `1..=6` is treated as the nearest level.
    pub(crate) fn heading_marker(&self, level: u8) -> &str {
        let index = usize::from(level).clamp(1, self.heading_markers.len()) - 1;
        &self.heading_markers[index]
    }
}

/// A marker without its control characters.
///
/// A marker opens a line, so a line break or an escape sequence in one would
/// break up every line it opens.
fn clean(marker: &str) -> String {
    marker.chars().filter(|c| !c.is_control()).collect()
}

/// `marker` followed by the space that sets it apart from the text it opens, or
/// nothing at all for an empty marker.
pub(crate) fn spaced(marker: &str) -> String {
    if marker.is_empty() {
        return String::new();
    }

    format!("{marker} ")
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
