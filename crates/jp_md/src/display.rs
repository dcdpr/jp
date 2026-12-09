//! Markup character selection for terminal markdown output.
//!
//! [`DisplayMode`] selects the default markup for all elements, and
//! [`DisplayOverrides`] overrides individual elements.
//! [`Markup`] holds the resolved result read by the renderer.
//! [`Hyperlinks`] decides whether link labels are written as hyperlinks.

use std::array;

/// Controls how markdown is shown in terminal output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// Render raw markdown syntax with terminal styling (`**bold**` keeps its
    /// asterisks, inline code keeps its backticks, code blocks keep their
    /// fences) so the output remains valid markdown.
    #[default]
    Source,

    /// Render markdown syntax into formatted terminal output: bold text without
    /// asterisks, inline code as a shaded span, and code blocks on a shaded
    /// background (with the language label on the top line and a blank bottom
    /// line).
    /// List items use `•`, blockquotes use `│`, task items replace the bullet
    /// with `☐` or `☑`, tables use box-drawing rules, and headings below
    /// level 1 keep their `#` markers.
    Rendered,
}

impl DisplayMode {
    /// Whether this is [`DisplayMode::Source`].
    #[must_use]
    pub const fn is_source(self) -> bool {
        matches!(self, Self::Source)
    }
}

/// Whether link labels are written as OSC 8 hyperlinks to their destinations.
///
/// Only an `http`, `https`, or `mailto` destination is linked.
/// Any other destination, such as a relative path or a URI an application
/// registers a scheme for, stays plain text with its URL shown.
/// A linked label is underlined unless the link style sets `underline` itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Hyperlinks {
    /// Labels are plain text.
    #[default]
    Off,

    /// Labels are hyperlinks, and the destination is still written after the
    /// label, so a label naming a different address than it opens is visible.
    ShowUrl,

    /// Labels are hyperlinks, and in [`DisplayMode::Rendered`] the destination
    /// is not written after a linked label.
    HideUrl,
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

/// Per-element overrides on top of a [`DisplayMode`].
///
/// Fields set to `None` inherit the display mode's default.
/// Markers are specified without a trailing space, and control characters are
/// stripped.
/// An empty string omits the marker.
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
            text.as_deref()
                .map_or_else(|| default.to_owned(), strip_control_chars)
        };
        let heading = |level: usize, text: &Option<String>| {
            // In rendered mode, level-1 headings are distinguished by style
            // alone; lower levels keep their `#` markers to show heading depth.
            let default = if rendered && level == 1 {
                String::new()
            } else {
                "#".repeat(level)
            };
            marker(text, &default)
        };
        let checkbox = |text: &Option<String>, default: &str| {
            text.as_deref()
                .map(strip_control_chars)
                .or_else(|| rendered.then(|| default.to_owned()))
        };

        let markers = &overrides.heading_marker;
        let by_level = [
            &markers.h1,
            &markers.h2,
            &markers.h3,
            &markers.h4,
            &markers.h5,
            &markers.h6,
        ];
        Self {
            mode,
            heading_markers: array::from_fn(|index| heading(index + 1, by_level[index])),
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

/// Strip control characters from a marker so embedded newlines or escape
/// sequences cannot corrupt line prefixes.
fn strip_control_chars(marker: &str) -> String {
    marker.chars().filter(|c| !c.is_control()).collect()
}

/// Return `marker` followed by a single space, or an empty string if `marker`
/// is empty.
pub(crate) fn spaced(marker: &str) -> String {
    if marker.is_empty() {
        return String::new();
    }

    format!("{marker} ")
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
