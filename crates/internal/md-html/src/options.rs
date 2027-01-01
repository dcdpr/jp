//! Configuration options for [`render_with`].
//!
//! [`render_with`]: crate::render_with

use std::{collections::BTreeMap, ops::Range};

/// HTML element structure and CSS classes emitted for Markdown constructs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Markup {
    /// Minimal HTML without theme-specific wrappers: `<pre><code>` for code
    /// blocks, `<div class="markdown-alert">` for alerts, bare checkboxes for
    /// task-list items, and raw HTML escaped as text.
    #[default]
    Plain,

    /// HTML elements and classes expected by `VitePress`'s default theme:
    ///
    /// - Code blocks are wrapped in `<div class="language-rust">` with a copy
    ///   button and language label.
    /// - Alerts use `<div class="tip custom-block github-alert">` with an
    ///   uppercase title (`TIP`).
    /// - Task-list items use `<li class="task-list-item">` with checkboxes of
    ///   class `task-list-item-checkbox` inside `contains-task-list` lists.
    /// - Tables and headings with anchors include `tabindex` for focus, and
    ///   headings include a trailing `header-anchor` permalink.
    /// - HTML comments are omitted.
    /// - A raw HTML block containing a single self-closing `PascalCase` tag
    ///   (such as `<TicketBoard />`) is emitted as a `<!--component ...-->`
    ///   comment wrapping the escaped tag so the caller can mount the
    ///   component.
    VitePress,
}

/// A link injected around a source byte range of plain text or a code span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLink {
    /// Source byte range wrapped by the link.
    pub range: Range<usize>,

    /// Destination URL for the `href` attribute.
    pub href: String,
}

/// Rendering options passed to [`render_with`].
///
/// [`render_with`]: crate::render_with
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Heading anchor `id` values keyed by 0-based starting line number.
    ///
    /// Callers are responsible for choosing unique IDs within the rendered
    /// page.
    pub anchors: BTreeMap<usize, String>,

    pub markup: Markup,

    /// Source byte ranges omitted from the rendered HTML.
    ///
    /// Blocks and inline elements contained within a range are omitted, and
    /// text overlapping a range is truncated at the range boundary.
    /// The first omitted block for range index `N` emits a `<!--omitted N-->`
    /// placeholder comment.
    /// When a range covers the leading items of a list, the placeholder
    /// precedes the list, and the remaining items render as a list of their
    /// own.
    pub omit: Vec<Range<usize>>,

    /// Extra links injected around unlinked text runs or code spans.
    ///
    /// A link is applied only when its range falls within a single text run or
    /// spans an entire code span outside an existing link.
    /// Other ranges (such as matches inside code blocks or link destinations)
    /// are ignored.
    pub links: Vec<TextLink>,

    /// Whether to parse and omit a leading `---` frontmatter block.
    ///
    /// When `false`, leading `---` lines are parsed as standard Markdown (a
    /// thematic break and a setext heading).
    pub front_matter: bool,

    /// Whether to omit source-mapped `<span>` wrappers around rendered text.
    ///
    /// Syntax-highlighting scope spans on code blocks are still emitted.
    pub omit_ranges: bool,

    /// Whether to merge continuation table rows into the preceding row.
    ///
    /// Markdown formatters sometimes wrap long table cells onto additional
    /// lines with an empty first cell:
    ///
    /// ```markdown
    /// | `Shutdown` | Clean shutdown request (`conversation |
    /// |            | kill`)                                |
    /// ```
    ///
    /// GFM parses that as two separate rows.
    /// When enabled, any body row after the first whose first cell is empty
    /// appends each cell as a new line in the corresponding cell above,
    /// rejoining split inline markup such as code spans.
    pub join_wrapped_rows: bool,

    /// Values for the `data-checklist-item` attribute on task-list checkboxes,
    /// keyed by 0-based starting line number.
    ///
    /// Applied only when `markup` is [`Markup::VitePress`].
    pub checklist: BTreeMap<usize, String>,
}
