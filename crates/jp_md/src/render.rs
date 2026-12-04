//! ANSI-aware terminal renderer for CommonMark ASTs.
//!
//! This module provides a custom formatter that walks a comrak AST and produces
//! CommonMark-like output with inline ANSI escape codes for terminal styling.
//!
//! Unlike comrak's built-in `format_commonmark`, this renderer is aware of ANSI
//! escape sequences and excludes them from line-width calculations.
//! This prevents the soft-wrapping logic from splitting escape sequences across
//! line boundaries, which would cause background colors to bleed to the end of
//! terminal lines.
//!
//! # Design
//!
//! The renderer is split into two layers:
//!
//! - [`TerminalWriter`] (in [`writer`]) handles the low-level output concerns:
//!   word-wrapping, ANSI escape tracking, column counting, and line-fill
//!   management.
//!
//! - [`TerminalFormatter`] (this module) walks the comrak AST and drives the
//!   writer, emitting CommonMark syntax and ANSI escapes for each node.
//!
//! [`writer`]: crate::writer

use std::{
    borrow::Cow,
    cmp::max,
    fmt::{self, Write},
    str::FromStr as _,
};

use comrak::{
    Node,
    nodes::{
        ListDelimType, ListType, NodeCodeBlock, NodeHeading, NodeHtmlBlock, NodeLink, NodeList,
        NodeMath, NodeTaskItem, NodeValue,
    },
};
use jp_term::{
    background::DefaultBackground,
    sanitize::{ContentClass, SanitizeMode, sanitize_decoded},
};
use syntect::{
    highlighting::{Color as ThemeColor, Highlighter, Theme},
    parsing::ScopeStack,
};

use crate::{
    format::{DisplayMode, HrStyle, SYNTAXES, escape_tokens},
    style::{
        BlockquoteStyles, Color, HeadingStyles, Intensity, LinkStyles, MarkdownStyleSheet, Style,
    },
    table,
    theme::terminal_color,
    writer::TerminalWriter,
};

/// Gray used where the theme names no color: the inline code background and the
/// blockquote foreground.
const FALLBACK_GRAY: Color = Color::Ansi256(248);

/// Opens a quoted line in rendered markdown.
const QUOTE_BAR: &str = "│ ";

/// Opens a bullet list item in rendered markdown.
const BULLET: &str = "• ";

/// How far the background of code in rendered markdown is moved from the
/// theme's background toward its foreground, in percent.
const CODE_BG_SHIFT: u16 = 15;

/// The scopes a theme is asked about for the color of code quoted in prose,
/// first choice first: inline raw markup, then a string literal.
const CODE_SCOPES: [&str; 2] = [
    "text.html.markdown markup.raw.inline.markdown",
    "source string.quoted.double",
];

/// Options controlling how horizontal rules are rendered.
pub struct HrOptions {
    /// The rendering style for horizontal rules.
    pub style: HrStyle,
}

/// Bundled inputs for the terminal renderer.
///
/// Groups the configuration the AST walker and the table formatter need so it
/// can be passed as a unit and re-derived for nested renders (table cells
/// disable wrapping and indent but inherit everything else).
#[derive(Clone, Copy)]
pub struct RenderOptions<'a> {
    /// Target line width for wrapping.
    /// `0` disables wrapping.
    pub width: usize,

    /// Width of the output terminal in columns, when known.
    ///
    /// The hard bound for blocks that are laid out rather than wrapped: a table
    /// wider than this would be broken up by the terminal's own line wrapping.
    /// `None` leaves those blocks unbounded, which is what piped and redirected
    /// output wants.
    pub terminal_width: Option<usize>,

    /// Table formatting options.
    pub table_options: &'a table::TableOptions,

    /// Horizontal rule rendering options.
    pub hr_options: &'a HrOptions,

    /// Syntax highlighting theme.
    pub theme: &'a Theme,

    /// Default background color applied to all content.
    pub default_background: Option<&'a DefaultBackground>,

    /// How markdown is shown.
    pub display_mode: DisplayMode,

    /// The background fenced code is shaded with when it is shown without its
    /// fences.
    ///
    /// `None` writes code blocks with their fences, on the default background.
    pub code_background: Option<&'a DefaultBackground>,

    /// Per-element style overrides.
    pub style_sheet: &'a MarkdownStyleSheet,

    /// Visual indent (in spaces) applied to wrap-routed content.
    pub indent: usize,

    /// Where the markdown comes from, and the sanitizer mode it is shown under.
    ///
    /// Decides how text the parser decoded from character references is
    /// filtered before it is written.
    /// `None` writes it as it is.
    pub content: Option<(ContentClass, SanitizeMode)>,
}

/// Format a comrak AST as styled terminal output.
///
/// This is the public entry point, called from [`Formatter::format_terminal`].
///
/// [`Formatter::format_terminal`]: crate::format::Formatter::format_terminal
pub fn format_terminal(
    root: Node<'_>,
    options: RenderOptions<'_>,
    output: &mut dyn Write,
) -> fmt::Result {
    let mut f = TerminalFormatter::new(root, options, output);
    f.format(root)
}

/// ANSI-aware CommonMark formatter for terminal output.
///
/// Walks a comrak AST and drives a [`TerminalWriter`] to produce styled
/// terminal output.
pub struct TerminalFormatter<'a, 'w> {
    /// The current node being formatted.
    node: Node<'a>,

    /// The terminal writer handling output and wrapping.
    writer: TerminalWriter<'w>,

    /// Renderer configuration (widths, theme, table and HR options).
    options: RenderOptions<'w>,

    /// Stack of ordered list start numbers.
    ol_stack: Vec<usize>,

    /// The style of every element: the renderer's defaults for the display mode
    /// and theme, with the caller's overrides on top.
    sheet: MarkdownStyleSheet,
}

impl<'a, 'w> TerminalFormatter<'a, 'w> {
    /// Create a new terminal formatter.
    pub fn new(node: Node<'a>, options: RenderOptions<'w>, output: &'w mut dyn Write) -> Self {
        Self {
            node,
            writer: TerminalWriter::new(
                output,
                options.width,
                options.default_background,
                options.indent,
            ),
            options,
            ol_stack: vec![],
            sheet: effective_sheet(options.display_mode, options.theme, options.style_sheet),
        }
    }

    /// Whether markdown is shown rendered, in place of its source.
    const fn rendered(&self) -> bool {
        matches!(self.options.display_mode, DisplayMode::Rendered)
    }

    /// Format the entire document.
    pub fn format(&mut self, root: Node<'a>) -> fmt::Result {
        enum Phase {
            /// Pre-order (entering).
            Pre,

            /// Post-order (exiting).
            Post,
        }

        // Emit the default background escape at the very start.
        if let Some(ref bg) = self.writer.default_background {
            self.writer.write_escape(&format!("\x1b[{}m", bg.param))?;
        }
        let mut stack = vec![(root, Phase::Pre)];

        while let Some((node, phase)) = stack.pop() {
            match phase {
                Phase::Pre => {
                    if self.format_node(node, true)? {
                        stack.push((node, Phase::Post));
                        for ch in node.reverse_children() {
                            stack.push((ch, Phase::Pre));
                        }
                    }
                }
                Phase::Post => {
                    self.format_node(node, false)?;
                }
            }
        }

        self.writer.finish()
    }

    /// Format a single node (entering or exiting).
    ///
    /// Returns `true` if children should be visited (only relevant for
    /// entering).
    fn format_node(&mut self, node: Node<'a>, entering: bool) -> Result<bool, fmt::Error> {
        self.node = node;

        // Track tight list context.
        let parent_node = node.parent();
        if entering {
            if parent_node.is_some_and(|p| {
                matches!(
                    p.data().value,
                    NodeValue::Item(..) | NodeValue::TaskItem(..)
                )
            }) {
                self.writer.in_tight_list_item = get_in_tight_list_item(node);
            }
        } else if matches!(node.data().value, NodeValue::List(..)) {
            self.writer.in_tight_list_item = parent_node.is_some_and(|p| {
                matches!(
                    p.data().value,
                    NodeValue::Item(..) | NodeValue::TaskItem(..)
                )
            }) && get_in_tight_list_item(node);
        }

        let next_is_block = node
            .next_sibling()
            .is_none_or(|next| next.data().value.block());

        match node.data().value {
            NodeValue::BlockQuote => self.format_block_quote(entering)?,
            NodeValue::List(..) => self.format_list(node, entering),
            NodeValue::Item(..) => self.format_item(node, entering)?,
            NodeValue::Heading(nh) => self.format_heading(nh, entering)?,
            NodeValue::CodeBlock(ref ncb) => self.format_code_block(node, ncb, entering)?,
            NodeValue::HtmlBlock(ref nhb) => self.format_html_block(nhb, entering)?,
            NodeValue::ThematicBreak => self.format_thematic_break(entering)?,
            NodeValue::Paragraph => self.format_paragraph(entering),
            NodeValue::Text(ref literal) => self.format_text(literal, entering)?,
            NodeValue::LineBreak => self.format_line_break(entering, next_is_block)?,
            NodeValue::SoftBreak => self.format_soft_break(entering)?,
            NodeValue::Code(ref code) => self.format_code(&code.literal, entering)?,
            NodeValue::HtmlInline(ref literal) => self.format_html_inline(literal, entering)?,
            NodeValue::Raw(ref literal) => self.format_raw(literal, entering)?,
            NodeValue::Strong
                if parent_node.is_none_or(|p| !matches!(p.data().value, NodeValue::Strong)) =>
            {
                self.format_strong(entering)?;
            }
            NodeValue::Emph => self.format_emph(node, entering)?,
            NodeValue::TaskItem(ref nti) => self.format_task_item(nti, node, entering)?,
            NodeValue::Strikethrough => self.format_strikethrough(entering)?,
            NodeValue::Underline => self.format_underline(entering)?,
            NodeValue::Link(ref nl) => return self.format_link(node, nl, entering),
            NodeValue::Image(ref nl) => self.format_image(nl, entering)?,
            NodeValue::Table(..) => return self.format_table_aligned(node, entering),
            NodeValue::FrontMatter(ref literal) if entering => {
                self.writer.output(literal, false)?;
            }
            NodeValue::Math(ref math) => self.format_math(math, entering)?,
            NodeValue::FootnoteDefinition(ref nfd) if entering => {
                self.writer.output(&format!("[^{}]: ", nfd.name), false)?;
            }
            NodeValue::FootnoteReference(ref nfr) if entering => {
                self.writer.output(&format!("[^{}]", nfr.name), false)?;
            }
            NodeValue::WikiLink(ref nl) => {
                if entering {
                    self.writer.output("[[", false)?;
                } else {
                    self.writer.output("|", false)?;
                    self.writer.output(&nl.url, false)?;
                    self.writer.output("]]", false)?;
                }
            }
            NodeValue::EscapedTag(tag) if entering => {
                self.writer.output(tag, false)?;
            }
            _ => {}
        }
        Ok(true)
    }

    /// Format a blockquote node.
    fn format_block_quote(&mut self, entering: bool) -> fmt::Result {
        let marker = if self.rendered() { QUOTE_BAR } else { "> " };
        let style = self.sheet.blockquote;

        if entering {
            self.writer.push_style(&style.body)?;
            self.writer.write_marker(marker, &style.marker)?;
            self.writer.begin_content = true;
            self.writer.push_prefix(marker, &style.marker);

            return Ok(());
        }

        self.writer.pop_prefix(marker.len());
        self.writer.pop_style()?;
        self.writer.blankline();

        Ok(())
    }

    /// Format a list node.
    ///
    /// Note: comrak's CommonMark serializer emits `<!-- end list -->` after a
    /// list that is immediately followed by another list or an indented code
    /// block, to disambiguate them on re-parse.
    /// The terminal renderer has no round-trip obligation — its output is
    /// never re-parsed as markdown — so we deliberately omit that marker to
    /// avoid visual noise.
    fn format_list(&mut self, node: Node<'a>, entering: bool) {
        let ol_start = match node.data().value {
            NodeValue::List(NodeList {
                list_type: ListType::Ordered,
                start,
                ..
            }) => Some(start),
            _ => None,
        };

        if entering {
            if let Some(start) = ol_start {
                self.ol_stack.push(start);
            }
            return;
        }

        if ol_start.is_some() {
            self.ol_stack.pop();
        }
    }

    /// Format a list item node.
    fn format_item(&mut self, node: Node<'a>, entering: bool) -> fmt::Result {
        let parent = match node.parent().expect("item must have parent").data().value {
            NodeValue::List(ref nl) => *nl,
            _ => unreachable!(),
        };

        let marker_width = if parent.list_type == ListType::Bullet {
            2
        } else {
            let mut listmarker = String::new();
            let list_number = self.ol_stack.last_mut().map_or(parent.start, |last_stack| {
                let n = *last_stack;
                if entering {
                    *last_stack += 1;
                }
                n
            });
            let delim = if parent.delimiter == ListDelimType::Paren {
                ")"
            } else {
                "."
            };
            write!(listmarker, "{list_number}{delim} ")?;
            listmarker.len()
        };

        if entering {
            if parent.list_type == ListType::Bullet {
                let marker = if self.rendered() { BULLET } else { "- " };
                self.writer
                    .write_marker(marker, &self.sheet.bullet_marker)?;
            } else {
                let list_number = self
                    .ol_stack
                    .last()
                    .map_or(parent.start, |last| last.saturating_sub(1));
                let delim = if parent.delimiter == ListDelimType::Paren {
                    ")"
                } else {
                    "."
                };
                let marker = format!("{list_number}{delim} ");
                self.writer
                    .write_marker(&marker, &self.sheet.ordered_marker)?;
            }
            self.writer.begin_content = true;
            self.writer
                .push_prefix(&" ".repeat(marker_width), &Style::default());

            return Ok(());
        }

        self.writer.pop_prefix(marker_width);
        self.writer.cr();

        Ok(())
    }

    /// Format a heading node.
    fn format_heading(&mut self, nh: NodeHeading, entering: bool) -> fmt::Result {
        if entering {
            // A top-level heading is told apart by its style alone. The levels
            // below it keep their marker: their styles do not tell every one of
            // them from the next.
            if !(self.rendered() && nh.level == 1) {
                let marker = format!("{} ", "#".repeat(usize::from(nh.level)));
                let style = self.sheet.heading_marker.for_level(nh.level);
                self.writer.write_marker(&marker, &style)?;
            }
            self.writer.begin_content = true;
            self.writer.no_linebreaks = true;
            self.writer
                .push_style(&self.sheet.heading.for_level(nh.level))?;

            return Ok(());
        }

        self.writer.pop_style()?;
        self.writer.no_linebreaks = false;
        self.writer.blankline();

        Ok(())
    }

    /// Format a fenced code block node.
    fn format_code_block(
        &mut self,
        node: Node<'a>,
        ncb: &NodeCodeBlock,
        entering: bool,
    ) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        let first_in_list_item = node.previous_sibling().is_none()
            && node.parent().is_some_and(|p| {
                matches!(
                    p.data().value,
                    NodeValue::Item(..) | NodeValue::TaskItem(..)
                )
            });

        if !first_in_list_item {
            self.writer.blankline();
        }

        let info = &ncb.info;
        let literal = &ncb.literal;

        if let Some(background) = self.options.code_background {
            return self.format_shaded_code_block(literal, info, background);
        }

        let fence_byte = if info.contains('`') { '~' } else { '`' };
        let numticks = max(
            3,
            longest_byte_sequence(literal.as_bytes(), fence_byte as u8) + 1,
        );

        // Opening fence + language tag.
        for _ in 0..numticks {
            self.writer.output(&fence_byte.to_string(), false)?;
        }
        if !info.is_empty() {
            let shown = self.decoded(info);
            self.writer.output(&shown, false)?;
        }
        self.writer.cr();

        // Content — try syntax highlighting, fall back to plain text.
        if let Some(highlighted) = highlight_code_block(literal, info, self.options.theme) {
            self.writer.write_raw(&highlighted, None)?;
        } else {
            self.writer.output(literal, false)?;
        }

        // Closing fence.
        self.writer.cr();
        for _ in 0..numticks {
            self.writer.output(&fence_byte.to_string(), false)?;
        }
        self.writer.blankline();

        Ok(())
    }

    /// Format a code block shaded with `background`, with a shaded line in
    /// place of each fence.
    ///
    /// The first line holds the info string, and is empty without one.
    /// The last line is empty.
    fn format_shaded_code_block(
        &mut self,
        literal: &str,
        info: &str,
        background: &DefaultBackground,
    ) -> fmt::Result {
        let mut content = String::new();
        if !info.is_empty() {
            let (open, close) = self.sheet.code_fence.escapes();
            write!(content, "{open}{}{close}", self.decoded(info))?;
        }
        content.push('\n');

        match highlight_code_block(literal, info, self.options.theme) {
            Some(highlighted) => content.push_str(&highlighted),
            None => content.push_str(literal),
        }
        if !literal.is_empty() && !literal.ends_with('\n') {
            content.push('\n');
        }
        content.push('\n');

        // The code starts on a line of its own, also when it is the first
        // thing in a list item and would otherwise follow the item's marker.
        // The line breaks go out through the writer's usual path, which knows
        // how many of them the output already ends with.
        self.writer.cr();
        self.writer.flush_line_breaks()?;
        self.writer.write_raw(&content, Some(background))?;
        self.writer.blankline();

        Ok(())
    }

    /// Format an HTML block node.
    fn format_html_block(&mut self, nhb: &NodeHtmlBlock, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.blankline();
        self.writer.output(&nhb.literal, false)?;
        self.writer.blankline();

        Ok(())
    }

    /// Format a thematic break (`-----`).
    fn format_thematic_break(&mut self, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.blankline();
        let style = self.sheet.thematic_break;
        match self.options.hr_options.style {
            HrStyle::Markdown => {
                self.writer.write_marker("-----", &style)?;
            }
            HrStyle::Line => {
                // A rule spans the text column, not the terminal, so it lines up
                // with the wrapped prose above and below it. Inside a
                // blockquote or a list item that column is narrowed by the
                // prefix each line carries.
                let width = self.writer.width.saturating_sub(self.writer.prefix_width());
                let line: String = "─".repeat(width.max(1));
                self.writer.write_marker(&line, &style)?;
            }
        }
        self.writer.blankline();

        Ok(())
    }

    /// Format a paragraph node.
    fn format_paragraph(&mut self, entering: bool) {
        if entering {
            return;
        }

        self.writer.blankline();
    }

    /// Format a text node.
    fn format_text(&mut self, literal: &str, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        let shown = self.decoded(literal);
        self.writer.output(&shown, true)?;
        Ok(())
    }

    /// `text` the parser decoded from character references, as the content's
    /// policy lets it be shown.
    ///
    /// A reference such as `&#27;` only becomes a real `ESC` during parsing,
    /// after the caller filtered the source.
    fn decoded<'t>(&self, text: &'t str) -> Cow<'t, str> {
        match self.options.content {
            Some((class, mode)) => sanitize_decoded(text, class, mode),
            None => Cow::Borrowed(text),
        }
    }

    /// Format a hard line break.
    fn format_line_break(&mut self, entering: bool, next_is_block: bool) -> fmt::Result {
        if !entering || next_is_block {
            return Ok(());
        }

        if !self.rendered() {
            self.writer.output("\\", false)?;
        }
        self.writer.cr();

        Ok(())
    }

    /// Format a soft line break.
    fn format_soft_break(&mut self, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        if !self.writer.no_linebreaks && self.writer.width == 0 {
            self.writer.cr();
        } else {
            self.writer.output(" ", true)?;
        }

        Ok(())
    }

    /// Format an inline code span.
    fn format_code(&mut self, literal: &str, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.push_style(&self.sheet.inline_code)?;
        if self.rendered() {
            // A span on a background of its own gets a column of it on either
            // side of its text. Without one, the padding would be read as
            // stray spaces.
            let padded = self.sheet.inline_code.bg.is_some();
            if padded {
                self.writer.output(" ", false)?;
            }
            self.write_code_literal(literal)?;
            if padded {
                self.writer.output(" ", false)?;
            }
        } else {
            self.write_code_span(literal)?;
        }
        self.writer.pop_style()
    }

    /// Write an inline code span between backticks, as markdown source.
    fn write_code_span(&mut self, literal: &str) -> fmt::Result {
        let numticks = shortest_unused_sequence(literal.as_bytes(), b'`');

        for _ in 0..numticks {
            self.writer.output("`", false)?;
        }

        let literal_bytes = literal.as_bytes();
        let all_space = literal_bytes
            .iter()
            .all(|&c| c == b' ' || c == b'\r' || c == b'\n');
        let has_edge_space = !literal_bytes.is_empty()
            && (literal_bytes[0] == b' ' || literal_bytes[literal_bytes.len() - 1] == b' ');
        let has_edge_backtick = !literal_bytes.is_empty()
            && (literal_bytes[0] == b'`' || literal_bytes[literal_bytes.len() - 1] == b'`');

        let pad = literal.is_empty() || has_edge_backtick || (!all_space && has_edge_space);
        if pad {
            self.writer.output(" ", false)?;
        }
        self.write_code_literal(literal)?;
        if pad {
            self.writer.output(" ", false)?;
        }
        for _ in 0..numticks {
            self.writer.output("`", false)?;
        }

        Ok(())
    }

    /// Write the literal of an inline code span, keeping runs of spaces intact.
    ///
    /// A lone space goes through the wrapping path, so a long span still breaks
    /// there: CommonMark reads a line ending inside a span back as a single
    /// space, which leaves the span's content unchanged.
    /// A run of two or more adjacent spaces is content that both collapsing and
    /// breaking would destroy: squeezing the run in a `grep` pattern into a
    /// single space asks for a different match.
    /// A run goes out verbatim and offers no break point.
    fn write_code_literal(&mut self, literal: &str) -> fmt::Result {
        let mut rest = literal;

        while let Some(offset) = rest.find(' ') {
            let (text, tail) = rest.split_at(offset);
            if !text.is_empty() {
                self.writer.output(text, false)?;
            }

            let spaces = tail.bytes().take_while(|&b| b == b' ').count();
            let (run, tail) = tail.split_at(spaces);
            self.writer
                .output(run, spaces == 1 && !self.writer.begin_line)?;
            rest = tail;
        }

        if !rest.is_empty() {
            self.writer.output(rest, false)?;
        }

        Ok(())
    }

    /// Format a math span (`$..$`, `$$..$$`, or ``$`..`$``).
    fn format_math(&mut self, math: &NodeMath, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        let delim = if math.dollar_math {
            if math.display_math { "$$" } else { "$" }
        } else {
            "$`"
        };
        let end_delim = if delim == "$`" { "`$" } else { delim };

        self.writer.push_style(&self.sheet.math)?;
        self.writer.output(delim, false)?;
        self.write_code_literal(&math.literal)?;
        self.writer.output(end_delim, false)?;
        self.writer.pop_style()
    }

    /// Format inline HTML.
    fn format_html_inline(&mut self, literal: &str, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.output(literal, false)?;
        Ok(())
    }

    /// Format a raw node (pass-through).
    fn format_raw(&mut self, literal: &str, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.output(literal, false)?;
        Ok(())
    }

    /// Format strongly emphasized text.
    fn format_strong(&mut self, entering: bool) -> fmt::Result {
        self.format_delimited("**", self.sheet.strong, entering)
    }

    /// Format an inline element written between two copies of `delimiter`.
    ///
    /// The delimiters sit inside the element's style, and are left out of
    /// rendered markdown.
    fn format_delimited(&mut self, delimiter: &str, style: Style, entering: bool) -> fmt::Result {
        if entering {
            self.writer.push_style(&style)?;
        }

        if !self.rendered() {
            self.writer.output(delimiter, false)?;
        }

        if !entering {
            self.writer.pop_style()?;
        }

        Ok(())
    }

    /// Format emphasized text with ANSI italic.
    fn format_emph(&mut self, node: Node<'a>, entering: bool) -> fmt::Result {
        let emph_delim = if node
            .parent()
            .is_some_and(|p| matches!(p.data().value, NodeValue::Emph))
            && node.next_sibling().is_none()
            && node.previous_sibling().is_none()
        {
            "_"
        } else {
            "*"
        };

        self.format_delimited(emph_delim, self.sheet.emph, entering)
    }

    /// Format a task list item with checkbox.
    fn format_task_item(
        &mut self,
        nti: &NodeTaskItem,
        node: Node<'a>,
        entering: bool,
    ) -> fmt::Result {
        if node
            .parent()
            .is_some_and(|p| matches!(p.data().value, NodeValue::List(_)))
        {
            self.format_item(node, entering)?;
        }

        if entering {
            let sym = nti.symbol.unwrap_or(' ');
            self.writer.output(&format!("[{sym}] "), false)?;
        }

        Ok(())
    }

    /// Format strikethrough text.
    fn format_strikethrough(&mut self, entering: bool) -> fmt::Result {
        self.format_delimited("~~", self.sheet.strikethrough, entering)
    }

    /// Format underlined text.
    fn format_underline(&mut self, entering: bool) -> fmt::Result {
        self.format_delimited("__", self.sheet.underline, entering)
    }

    /// Format a link (autolink or inline).
    fn format_link(
        &mut self,
        node: Node<'a>,
        nl: &NodeLink,
        entering: bool,
    ) -> Result<bool, fmt::Error> {
        if self.rendered() {
            return self.format_rendered_link(node, nl, entering);
        }

        if is_autolink(node, nl) {
            if entering {
                let url = self.decoded(&nl.url);
                let url = url.strip_prefix("mailto:").unwrap_or(&url);
                self.writer.output("<", false)?;
                self.writer.output(url, false)?;
                self.writer.output(">", false)?;
                return Ok(false);
            }
        } else if entering {
            self.writer.output("[", false)?;
        } else {
            self.writer.output("](", false)?;
            let url = self.decoded(&nl.url);
            self.writer.output(&url, false)?;
            if !nl.title.is_empty() {
                let title = self.decoded(&nl.title);
                self.writer.output(" \"", false)?;
                self.writer.output(&title, false)?;
                self.writer.output("\"", false)?;
            }
            self.writer.output(")", false)?;
        }

        Ok(true)
    }

    /// Format a link as its styled label, followed by its destination when the
    /// label does not already show it.
    ///
    /// The destination stays on screen because the label is the author's choice
    /// of words, and says nothing reliable about where the link leads.
    fn format_rendered_link(
        &mut self,
        node: Node<'a>,
        nl: &NodeLink,
        entering: bool,
    ) -> Result<bool, fmt::Error> {
        let url = self.decoded(&nl.url);
        let url = url.strip_prefix("mailto:").unwrap_or(&url);

        if entering {
            self.writer.push_style(&self.sheet.link.text)?;
            if !is_autolink(node, nl) {
                return Ok(true);
            }

            self.writer.output(url, false)?;
            self.writer.pop_style()?;
            return Ok(false);
        }

        self.writer.pop_style()?;
        if url.is_empty() || plain_text(node) == url {
            return Ok(true);
        }

        self.writer.output(" ", true)?;
        self.writer.push_style(&self.sheet.link.url)?;
        self.writer.output("(", false)?;
        self.writer.output(url, false)?;
        self.writer.output(")", false)?;
        self.writer.pop_style()?;

        Ok(true)
    }

    /// Format an image.
    fn format_image(&mut self, nl: &NodeLink, entering: bool) -> fmt::Result {
        if entering {
            self.writer.output("![", false)?;
        } else {
            self.writer.output("](", false)?;
            let url = self.decoded(&nl.url);
            self.writer.output(&url, false)?;
            if !nl.title.is_empty() {
                let title = self.decoded(&nl.title);
                self.writer.output(" \"", false)?;
                self.writer.output(&title, false)?;
                self.writer.output("\"", false)?;
            }
            self.writer.output(")", false)?;
        }

        Ok(())
    }

    /// Format a table with aligned columns.
    fn format_table_aligned(&mut self, node: Node<'a>, entering: bool) -> Result<bool, fmt::Error> {
        if !entering {
            self.writer.blankline();
            return Ok(false);
        }

        self.writer.blankline();

        // The table is emitted with wrapping disabled, so it has to fit the
        // terminal on its own. The writer prepends its prefix (list indent,
        // blockquote markers) to every row, so that comes off the budget. A
        // prefix that eats the whole terminal leaves `Some(0)`, which is a
        // known-empty budget rather than an unknown one.
        let budget = self
            .options
            .terminal_width
            .map(|width| width.saturating_sub(self.writer.prefix_width()));

        if let Some(rendered) = table::format_table(node, self.options, budget) {
            self.writer.output(&rendered, false)?;
        }

        Ok(false)
    }
}

impl Write for TerminalFormatter<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.writer.output(s, false)
    }
}

/// Check if the current node is in a tight list item.
fn get_in_tight_list_item(node: Node<'_>) -> bool {
    let mut current = Some(node);
    while let Some(n) = current {
        match n.data().value {
            NodeValue::Item(..) | NodeValue::TaskItem(..) => {
                if let Some(list_node) = n.parent()
                    && let NodeValue::List(ref nl) = list_node.data().value
                {
                    return nl.tight;
                }
                return false;
            }
            _ => {
                current = n.parent();
            }
        }
    }

    false
}

/// Check if a link node is an autolink.
fn is_autolink(node: Node<'_>, nl: &NodeLink) -> bool {
    if nl.url.is_empty() || !nl.title.is_empty() {
        return false;
    }

    let link_text = match node.first_child() {
        None => return false,
        Some(child) => match child.data().value {
            NodeValue::Text(ref t) => t.clone(),
            _ => return false,
        },
    };

    let url = nl.url.strip_prefix("mailto:").unwrap_or(&nl.url);
    url == link_text.as_ref()
}

/// The text of `node` as a reader sees it: its text and code spans, without the
/// markup around them.
fn plain_text(node: Node<'_>) -> String {
    let mut text = String::new();
    for descendant in node.descendants() {
        match descendant.data().value {
            NodeValue::Text(ref literal) => text.push_str(literal),
            NodeValue::Code(ref code) => text.push_str(&code.literal),
            _ => {}
        }
    }
    text
}

/// Find the longest consecutive sequence of `ch` in `buffer`.
fn longest_byte_sequence(buffer: &[u8], ch: u8) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for &c in buffer {
        if c == ch {
            current += 1;
        } else {
            if current > longest {
                longest = current;
            }
            current = 0;
        }
    }

    max(longest, current)
}

/// Find the shortest sequence length of `f` not present in `buffer`.
fn shortest_unused_sequence(buffer: &[u8], f: u8) -> usize {
    let mut used = std::collections::HashSet::new();
    let mut current = 0;
    for &c in buffer {
        if c == f {
            current += 1;
        } else {
            if current > 0 {
                used.insert(current);
            }
            current = 0;
        }
    }

    if current > 0 {
        used.insert(current);
    }

    let mut i = 1;
    while used.contains(&i) {
        i += 1;
    }

    i
}

/// The style of every element for `mode` and `theme`, with `overrides` on top.
pub fn effective_sheet(
    mode: DisplayMode,
    theme: &Theme,
    overrides: &MarkdownStyleSheet,
) -> MarkdownStyleSheet {
    let sheet = match mode {
        DisplayMode::Source => source_sheet(theme),
        DisplayMode::Rendered => source_sheet(theme).overlay(rendered_sheet(theme)),
    };

    sheet.overlay(*overrides)
}

/// The styles of markdown shown as source.
fn source_sheet(theme: &Theme) -> MarkdownStyleSheet {
    let bold = Style {
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };

    MarkdownStyleSheet {
        heading: HeadingStyles::all(bold),
        inline_code: Style {
            bg: theme_bg(theme),
            ..Style::default()
        },
        blockquote: BlockquoteStyles {
            body: Style {
                fg: theme_blockquote_fg(theme),
                ..Style::default()
            },
            ..BlockquoteStyles::default()
        },
        strong: bold,
        emph: Style {
            italic: Some(true),
            ..Style::default()
        },
        underline: Style {
            underline: Some(true),
            ..Style::default()
        },
        strikethrough: Style {
            strikethrough: Some(true),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// What rendered markdown adds to [`source_sheet`]: the styles that stand in
/// for the syntax characters it leaves out.
///
/// Colors are the terminal's own palette entries, so they follow the user's
/// color scheme.
/// Code is the exception: it sits on a background taken from the theme, so its
/// foreground comes from the theme too, and the two stay readable together
/// whatever the terminal's own colors are.
/// A theme with no background for code leaves inline code marked by its
/// foreground alone.
fn rendered_sheet(theme: &Theme) -> MarkdownStyleSheet {
    /// Palette entry of the terminal's magenta.
    const MAGENTA: Color = Color::Ansi256(5);
    /// Palette entry of the terminal's cyan.
    const CYAN: Color = Color::Ansi256(6);
    /// Palette entry of the terminal's green.
    const GREEN: Color = Color::Ansi256(2);
    /// Palette entry of the terminal's blue.
    const BLUE: Color = Color::Ansi256(4);

    let dim = Style {
        intensity: Some(Intensity::Dim),
        ..Style::default()
    };
    let colored = |fg| Style {
        fg: Some(fg),
        ..Style::default()
    };
    let code_fg = theme_code_fg(theme);

    MarkdownStyleSheet {
        heading: HeadingStyles {
            h1: colored(MAGENTA),
            h2: colored(CYAN),
            h3: colored(GREEN),
            ..HeadingStyles::default()
        },
        heading_marker: HeadingStyles::all(dim),
        bullet_marker: dim,
        inline_code: Style {
            fg: code_fg,
            bg: code_bg(theme),
            ..Style::default()
        },
        code_fence: Style {
            fg: code_fg,
            intensity: Some(Intensity::Dim),
            ..Style::default()
        },
        blockquote: BlockquoteStyles {
            marker: dim,
            ..BlockquoteStyles::default()
        },
        link: LinkStyles {
            text: Style {
                fg: Some(BLUE),
                underline: Some(true),
                ..Style::default()
            },
            url: dim,
        },
        thematic_break: dim,
        ..MarkdownStyleSheet::default()
    }
}

/// The theme's background color: gray when the theme has no such setting, and
/// `None` when the theme uses the terminal's own background.
fn theme_bg(theme: &Theme) -> Option<Color> {
    theme
        .settings
        .background
        .map_or(Some(FALLBACK_GRAY), terminal_color)
}

/// The background of code in rendered markdown, or `None` when the theme has
/// none to offer.
///
/// For a theme in RGB colors it is the theme's background, moved
/// [`CODE_BG_SHIFT`] percent of the way toward its foreground.
/// A terminal set to the theme's own colors shows the theme's background as no
/// background at all, which is why it is not used as it is.
///
/// A theme that names those two colors through the terminal's palette leaves
/// nothing to mix.
/// Its gutter background is used in their place: in a base16 theme that is the
/// palette's lighter background.
pub fn code_bg(theme: &Theme) -> Option<Color> {
    let settings = &theme.settings;
    let rgb = |color: Option<ThemeColor>| match color.and_then(terminal_color) {
        Some(Color::Rgb { r, g, b }) => Some((r, g, b)),
        _ => None,
    };

    if let (Some(bg), Some(fg)) = (rgb(settings.background), rgb(settings.foreground)) {
        return Some(Color::Rgb {
            r: shift(bg.0, fg.0),
            g: shift(bg.1, fg.1),
            b: shift(bg.2, fg.2),
        });
    }

    settings.gutter.and_then(terminal_color)
}

/// A color channel moved [`CODE_BG_SHIFT`] percent of the way from `from` to
/// `to`.
fn shift(from: u8, to: u8) -> u8 {
    let mixed =
        (u16::from(from) * (100 - CODE_BG_SHIFT) + u16::from(to) * CODE_BG_SHIFT + 50) / 100;

    // A weighted average of two `u8` values is itself within `u8`.
    u8::try_from(mixed).unwrap_or(u8::MAX)
}

/// The foreground of code quoted in prose: the first color the theme gives one
/// of [`CODE_SCOPES`] that differs from its plain text.
///
/// Falls back to the theme's plain foreground when it colors none of them.
fn theme_code_fg(theme: &Theme) -> Option<Color> {
    let highlighter = Highlighter::new(theme);
    let plain = highlighter.get_default().foreground;

    CODE_SCOPES
        .iter()
        .filter_map(|scopes| ScopeStack::from_str(scopes).ok())
        .map(|stack| highlighter.style_for_stack(stack.as_slice()).foreground)
        .find(|fg| *fg != plain)
        .or(theme.settings.foreground)
        .and_then(terminal_color)
}

/// The foreground color of quoted text: the theme's gutter foreground, gray
/// when the theme has no such setting, and `None` when the theme uses the
/// terminal's own foreground for it.
fn theme_blockquote_fg(theme: &Theme) -> Option<Color> {
    theme
        .settings
        .gutter_foreground
        .map_or(Some(FALLBACK_GRAY), terminal_color)
}

/// Syntax-highlight a code block using `syntect`.
///
/// Returns `Some(highlighted)` on success, or `None` if the language is empty
/// or not recognized.
/// The caller should fall back to plain rendering.
fn highlight_code_block(literal: &str, language: &str, theme: &Theme) -> Option<String> {
    if language.is_empty() {
        return None;
    }

    let syntax = SYNTAXES.find_syntax_by_token(language)?;

    let mut h = syntect::easy::HighlightLines::new(syntax, theme);
    let mut buf = String::new();

    for line in syntect::util::LinesWithEndings::from(literal) {
        let ranges = h.highlight_line(line, &SYNTAXES).ok()?;
        buf.push_str(&escape_tokens(&ranges));
    }

    // Reset colors at the end of the block.
    buf.push_str("\x1b[0m");
    Some(buf)
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
