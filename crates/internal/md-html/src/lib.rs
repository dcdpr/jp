//! Markdown-to-HTML rendering with source byte ranges on every rendered text
//! span.
//!
//! [`render`] parses Markdown with comrak and wraps each run of rendered text
//! in one of three `<span>` variants:
//!
//! - `<span data-s="S" data-e="E">`: the rendered text matches `source[S..E]`
//!   character for character, so a byte offset into the text maps directly to
//!   an offset from `S`.
//! - `<span data-s="S" data-e="E" data-atom>`: the rendered text represents
//!   `source[S..E]` as an indivisible unit, such as `|` rendered from an
//!   escaped pipe (`\|`) in a table cell or the default title ("Note")
//!   synthesized for an `[!NOTE]` alert marker.
//! - `<span class="unmapped">`: the source range reported by comrak does not
//!   match the rendered text, so no byte range is attached.
//!
//! A fenced code block with a recognized language carries the `hl` class
//! alongside `language-...`.
//! Each line is split into mapped spans per token, nested in spans whose
//! classes name the `TextMate` scope atoms (for example, `hl-keyword hl-control
//! hl-rust`).
//! [`highlight_css`] generates the stylesheet for a light/dark theme pair using
//! `prefers-color-scheme`, and [`highlight_css_by_class`] scopes the two themes
//! to a class on `<html>`.
//!
//! `S` and `E` are UTF-8 byte offsets into the string passed to [`render`], and
//! `E` is exclusive.
//! Markdown syntax (emphasis markers, backticks, link destinations, list
//! markers) produces no rendered text and is not wrapped in a span.
//! Whitespace inserted by the renderer between spans (line endings, and the
//! space that replaces a line ending inside a wrapped code span) is also
//! outside any span.
//!
//! Raw HTML in the source is escaped and rendered as text, and link or image
//! destinations with a `javascript:`, `vbscript:`, `file:`, or non-image
//! `data:` scheme are stripped.
//!
//! [`render_with_anchors`] also gives headings the `id`s its caller names, for
//! `#fragment` links to land on.
//!
//! [`render_with`] accepts [`Options`] to configure heading `id`s, [`Markup`],
//! omitted byte ranges, and extra links on text spans.
//! [`render_fragments`] renders the inline content of individual byte ranges
//! for callers that assemble part of a document separately.
//!
//! [`render_text`] renders plain text as preformatted HTML (`<pre>`), wrapping
//! each line in a `<span>` with its source byte range.
//!
//! [`Lines`] converts between byte offsets and 1-based line and column
//! positions.
//!
//! See `docs/rfd/124-source-mapped-markdown-rendering.md`.

mod formatter;
mod options;
mod position;
mod range;
mod span;
mod syntax;
mod text;

use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
    ops::Range,
};

use comrak::{
    Arena, Options as ParseOptions, html::format_document_with_formatter, nodes::Node,
    options::Plugins, parse_document,
};

pub use crate::{
    options::{Markup, Options, TextLink},
    position::{LineColumn, Lines},
    syntax::{css as highlight_css, css_by_class as highlight_css_by_class},
    text::render_text,
};

/// Text rendered to HTML by [`render`] or [`render_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub html: String,
}

/// Render Markdown to HTML with source byte ranges on every text span.
///
/// `source` is parsed as CommonMark with GitHub tables, strikethrough,
/// autolinks, task lists, and alerts.
/// Offsets index into `source` as passed; callers that transform the Markdown
/// before rendering must map offsets back to the original input themselves.
#[must_use]
pub fn render(source: &str) -> Rendered {
    render_with_anchors(source, &BTreeMap::new())
}

/// Render Markdown as [`render`] does, with an `id` on the headings `anchors`
/// names.
///
/// `anchors` maps the 0-based index of the line a heading starts on to the `id`
/// that heading gets; a heading on any other line gets none.
/// The caller decides the ids, and keeps them unique in the page the HTML goes
/// into.
#[must_use]
pub fn render_with_anchors(source: &str, anchors: &BTreeMap<usize, String>) -> Rendered {
    render_with(source, &Options {
        anchors: anchors.clone(),
        ..Options::default()
    })
}

/// Render Markdown to HTML with source byte ranges, configured by `options`.
#[must_use]
pub fn render_with(source: &str, options: &Options) -> Rendered {
    let parse = parse_options(options);
    let arena = Arena::new();
    let root = parse_document(&arena, source, &parse);

    Rendered {
        html: format(root, &parse, source, options, None),
    }
}

/// Render the inline content of each byte range in `ranges` without its
/// enclosing block tags.
///
/// Inline elements that extend beyond a range omit their wrapper tags, and text
/// extending beyond a range is truncated at the range boundary.
/// [`Options::omit`] is ignored, so a range may target source bytes omitted
/// from the full document.
/// Invalid ranges (inverted, out of bounds, or not on UTF-8 character
/// boundaries) produce an empty string.
#[must_use]
pub fn render_fragments(source: &str, options: &Options, ranges: &[Range<usize>]) -> Vec<String> {
    let parse = parse_options(options);
    let arena = Arena::new();
    let root = parse_document(&arena, source, &parse);

    ranges
        .iter()
        .map(|range| {
            let valid = range.start <= range.end
                && source.is_char_boundary(range.start)
                && source.is_char_boundary(range.end);
            if !valid {
                return String::new();
            }

            format(root, &parse, source, options, Some(range.clone()))
        })
        .collect()
}

/// Format the parsed AST `root` from `source`, or only the inline content
/// within `fragment`.
fn format(
    root: Node<'_>,
    parse: &ParseOptions<'_>,
    source: &str,
    options: &Options,
    fragment: Option<Range<usize>>,
) -> String {
    let document = formatter::Document {
        lines: Lines::new(source),
        options,
        fragment,
        marked: RefCell::new(vec![]),
        inline: false,
        definitions: OnceCell::new(),
    };

    let mut html = String::new();
    // Writing to a `String` cannot fail.
    let _ = format_document_with_formatter(
        root,
        parse,
        &mut html,
        &Plugins::default(),
        formatter::format_node,
        &document,
    );

    html
}

/// Build comrak parse and render options from `rendering`.
fn parse_options(rendering: &Options) -> ParseOptions<'static> {
    let mut options = ParseOptions::default();
    if rendering.front_matter {
        options.extension.front_matter_delimiter = Some("---".to_owned());
    }
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.alerts = true;
    // Emit backslash escapes as separate AST nodes so adjacent text nodes have
    // source positions that exclude the backslash.
    options.parse.escaped_char_spans = true;
    // Add `contains-task-list` to lists containing task-list items.
    options.render.tasklist_classes = rendering.markup == Markup::VitePress;

    options
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
