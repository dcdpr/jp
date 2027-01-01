//! Custom node formatter for comrak's HTML renderer.
//!
//! Delegates structural elements to comrak and overrides text nodes, code
//! spans, code blocks, raw HTML, alerts, task-list items, tables, and headings
//! so that every rendered text run is wrapped in a `<span>`, fenced code blocks
//! are syntax-highlighted (`syntax`), headings carry anchor IDs, and HTML
//! elements follow the configured [`Markup`].
//!
//! [`format_node`] also applies [`Options::omit`] and [`Options::links`].
//! When [`Document::fragment`] is set, it emits only the inline content within
//! that byte range.

use std::{
    cell::{OnceCell, RefCell},
    fmt::{self, Write as _},
    ops::Range,
};

use comrak::{
    html::{ChildRendering, Context, format_node_default},
    nodes::{LineColumn, Node, NodeAlert, NodeCode, NodeCodeBlock, NodeHtmlBlock, NodeValue},
};

use crate::{
    options::{Markup, Options},
    position::{Lines, split_lines},
    range,
    span::Spans,
    syntax::{Highlighter, Token},
};

mod table;

/// Formatting state shared across nodes while rendering a document.
pub(crate) struct Document<'a> {
    /// Line index over the original Markdown source.
    pub lines: Lines<'a>,

    pub options: &'a Options,

    /// Optional byte range restricting output to its inline content.
    pub fragment: Option<Range<usize>>,

    /// Indices into [`Options::omit`] that have already emitted a placeholder
    /// comment.
    pub marked: RefCell<Vec<usize>>,

    /// Whether this document is a standalone re-parsed table cell.
    ///
    /// Block wrapper tags are omitted, and column offsets account for escaped
    /// pipes (`\|`) counted as a single column by comrak.
    pub inline: bool,

    /// Cached link reference definitions extracted from the source for
    /// standalone table-cell parsing.
    pub definitions: OnceCell<String>,
}

impl Document<'_> {
    fn vitepress(&self) -> bool {
        self.options.markup == Markup::VitePress
    }

    /// Return the starting position of the table cell enclosing `node`, if any.
    ///
    /// Standalone re-parsed table cells treat column 1 of each line as the cell
    /// start.
    fn cell_start(&self, node: Node<'_>) -> Option<LineColumn> {
        if self.inline {
            let line = node.data().sourcepos.start.line;
            return Some(LineColumn { line, column: 1 });
        }

        node.ancestors().skip(1).find_map(|ancestor| {
            let data = ancestor.data();
            matches!(data.value, NodeValue::TableCell).then_some(data.sourcepos.start)
        })
    }

    pub(crate) fn spans(&self) -> Spans {
        Spans {
            omitted: self.options.omit_ranges,
        }
    }
}

/// A source byte range of text and the optional link wrapping it.
struct Piece<'a> {
    range: Range<usize>,
    href: Option<&'a str>,
}

/// Format `node` on AST entry or exit.
pub(crate) fn format_node(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
) -> Result<ChildRendering, fmt::Error> {
    let document = context.user;
    if matches!(node.data().value, NodeValue::Document) {
        return Ok(ChildRendering::HTML);
    }
    if document.inline && node.data().value.block() {
        return Ok(ChildRendering::HTML);
    }
    if let Some(fragment) = &document.fragment {
        return format_in_fragment(context, node, entering, fragment);
    }
    if let Some(index) = omitted(document, node) {
        if entering && node.data().value.block() {
            mark_omission(context, index)?;
        }
        return Ok(ChildRendering::Skip);
    }
    if entering && let Some(index) = leading_omission(document, node) {
        // Emit the placeholder before the opening list tag so the remaining
        // items form a complete list after the placeholder.
        mark_omission(context, index)?;
        retighten(document, node);
    }

    format_shown(context, node, entering)
}

/// Format a non-omitted node according to the active [`Markup`] and
/// [`Options`].
fn format_shown(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
) -> Result<ChildRendering, fmt::Error> {
    if let Some(rendering) = format_by_options(context, node, entering)? {
        return Ok(rendering);
    }

    match node.data().value {
        NodeValue::Heading(ref heading) => heading_tag(context, node, heading.level, entering)?,
        NodeValue::Text(ref literal) => inline(context, node, literal, entering)?,
        NodeValue::HtmlInline(ref literal) => inline(context, node, literal, entering)?,
        NodeValue::Code(ref code) => code_span(context, node, code, entering)?,
        NodeValue::CodeBlock(ref block) => code_block(context, node, block, entering)?,
        NodeValue::HtmlBlock(ref block) => html_block(context, node, block, entering)?,
        NodeValue::Alert(ref alert) => alert_block(context, node, alert, entering)?,
        _ => return format_node_default(context, node, entering),
    }

    Ok(ChildRendering::HTML)
}

/// Handle nodes overridden by [`Markup::VitePress`] or
/// [`Options::join_wrapped_rows`].
///
/// Returns `None` when `node` should fall through to standard formatting.
fn format_by_options(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
) -> Result<Option<ChildRendering>, fmt::Error> {
    if context.user.vitepress() && format_vitepress(context, node, entering)? {
        return Ok(Some(ChildRendering::HTML));
    }
    if context.user.options.join_wrapped_rows {
        return table::wrapped_row(context, node, entering);
    }

    Ok(None)
}

/// Format nodes with `VitePress`-specific output: inline HTML comments,
/// task-list items, loose task-item paragraphs, and tables.
///
/// Returns `true` if `node` was handled.
fn format_vitepress(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
) -> Result<bool, fmt::Error> {
    match node.data().value {
        NodeValue::HtmlInline(ref literal) if is_comment(literal) => {}
        NodeValue::TaskItem(_) => task_item(context, node, entering)?,
        // Delegate closing `</p>` to comrak's default formatter.
        NodeValue::Paragraph if entering && opens_loose_task_item(node) => {
            context.cr()?;
            context.write_str("<p>")?;
            if let Some(item) = node.parent() {
                checkbox(context, item)?;
            }
        }
        // Delegate closing `</tbody></table>` to comrak's default formatter.
        NodeValue::Table(_) if entering => {
            context.cr()?;
            context.write_str("<table tabindex=\"0\">")?;
            context.lf()?;
        }
        _ => return Ok(false),
    }

    Ok(true)
}

/// Format `node` when rendering only the inline content inside `fragment`.
///
/// Block nodes emit their children without wrapper tags.
/// Inline elements contained inside `fragment` render normally; those extending
/// past `fragment` omit their wrapper tags.
fn format_in_fragment(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
    fragment: &Range<usize>,
) -> Result<ChildRendering, fmt::Error> {
    let block = node.data().value.block();
    let Some(range) = node_range(context.user, node) else {
        return Ok(if block {
            ChildRendering::HTML
        } else {
            ChildRendering::Skip
        });
    };
    if range.end <= fragment.start || fragment.end <= range.start {
        return Ok(ChildRendering::Skip);
    }
    if block {
        return Ok(ChildRendering::HTML);
    }

    let inside = fragment.start <= range.start && range.end <= fragment.end;
    let text = matches!(
        node.data().value,
        NodeValue::Text(_) | NodeValue::HtmlInline(_)
    );
    let code = matches!(node.data().value, NodeValue::Code(_));
    if inside || text {
        return format_shown(context, node, entering);
    }

    // Emit a code span only when it falls completely inside `fragment`.
    Ok(if code {
        ChildRendering::Skip
    } else {
        ChildRendering::HTML
    })
}

/// Return the source byte range spanned by `node`.
fn node_range(document: &Document<'_>, node: Node<'_>) -> Option<Range<usize>> {
    range::node(
        &document.lines,
        node.data().sourcepos,
        document.cell_start(node),
    )
}

/// Return the index in [`Options::omit`] containing `node`, if any.
fn omitted(document: &Document<'_>, node: Node<'_>) -> Option<usize> {
    let omit = &document.options.omit;
    if omit.is_empty() {
        return None;
    }
    let range = node_range(document, node)?;

    omit.iter()
        .position(|omitted| omitted.start <= range.start && range.end <= omitted.end)
}

/// Return the index in [`Options::omit`] containing the first item of list
/// `node`, if `node` is a list whose first item is omitted.
fn leading_omission(document: &Document<'_>, node: Node<'_>) -> Option<usize> {
    if !matches!(node.data().value, NodeValue::List(_)) {
        return None;
    }

    omitted(document, node.first_child()?)
}

/// Recompute whether `list` is tight based only on its non-omitted items.
///
/// A blank line between an omitted item and the following item makes comrak
/// parse the list as loose.
/// The remaining list is loose only if a blank line separates two remaining
/// items or two blocks inside a remaining item.
fn retighten(document: &Document<'_>, list: Node<'_>) {
    let lines = &document.lines;
    let follows_blank_line = |node: Node<'_>| {
        let line = node.data().sourcepos.start.line;
        line.checked_sub(1)
            .and_then(|before| lines.line_range(before))
            .and_then(|range| lines.text().get(range))
            // Inside a block quote, a blank line still carries the `>` marker.
            .is_some_and(|before| before.trim_matches([' ', '\t', '>']).is_empty())
    };
    let loose = list
        .children()
        .filter(|item| omitted(document, item).is_none())
        .enumerate()
        .any(|(index, item)| {
            (index > 0 && follows_blank_line(item))
                || item.children().skip(1).any(&follows_blank_line)
        });

    if let NodeValue::List(ref mut list) = list.data_mut().value {
        list.tight = !loose;
    }
}

/// Emit the `<!--omitted {index}-->` placeholder once for omitted range
/// `index`.
fn mark_omission(context: &mut Context<'_, '_, &Document<'_>>, index: usize) -> fmt::Result {
    let document = context.user;
    if document.marked.borrow().contains(&index) {
        return Ok(());
    }
    document.marked.borrow_mut().push(index);

    context.cr()?;
    write!(context, "<!--omitted {index}-->")?;
    context.lf()
}

/// Subtract `omit` ranges from `range`, returning the remaining subranges in
/// order.
///
/// Ranges in `omit` that do not fall on UTF-8 character boundaries in `text`
/// are ignored.
fn without(text: &str, range: Range<usize>, omit: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut cuts: Vec<&Range<usize>> = omit
        .iter()
        .filter(|cut| cut.start < range.end && range.start < cut.end)
        .filter(|cut| text.is_char_boundary(cut.start) && text.is_char_boundary(cut.end))
        .collect();
    if cuts.is_empty() {
        return vec![range];
    }
    cuts.sort_by_key(|cut| cut.start);

    let mut kept = vec![];
    let mut from = range.start;
    for cut in cuts {
        if cut.start > from {
            kept.push(from..cut.start);
        }
        from = from.max(cut.end);
    }
    if from < range.end {
        kept.push(from..range.end);
    }

    kept
}

/// Split `range` into rendered text pieces after applying
/// [`Document::fragment`] or [`Options::omit`], wrapping subranges matched by
/// [`Options::links`] when `linkable` is `true`.
fn pieces<'a>(document: &Document<'a>, range: Range<usize>, linkable: bool) -> Vec<Piece<'a>> {
    let options = document.options;
    let text = document.lines.text();
    let shown = match &document.fragment {
        Some(fragment) => {
            let inside = range.start.max(fragment.start)..range.end.min(fragment.end);
            Some(inside)
                .filter(|inside| inside.start < inside.end)
                .into_iter()
                .collect()
        }
        None => without(text, range, &options.omit),
    };

    let mut pieces = vec![];
    for shown in shown {
        let mut links: Vec<_> = options
            .links
            .iter()
            .filter(|_| linkable)
            .filter(|link| shown.start <= link.range.start && link.range.end <= shown.end)
            .filter(|link| link.range.start < link.range.end)
            .filter(|link| {
                text.is_char_boundary(link.range.start) && text.is_char_boundary(link.range.end)
            })
            .collect();
        links.sort_by_key(|link| link.range.start);

        let mut from = shown.start;
        for link in links {
            // Skip links that overlap the previous link.
            if link.range.start < from {
                continue;
            }
            if link.range.start > from {
                pieces.push(Piece {
                    range: from..link.range.start,
                    href: None,
                });
            }
            pieces.push(Piece {
                range: link.range.clone(),
                href: Some(&link.href),
            });
            from = link.range.end;
        }
        if from < shown.end {
            pieces.push(Piece {
                range: from..shown.end,
                href: None,
            });
        }
    }

    pieces
}

/// Return `true` if `node` is inside a link or an image.
fn in_link(node: Node<'_>) -> bool {
    node.ancestors().skip(1).any(|ancestor| {
        matches!(
            ancestor.data().value,
            NodeValue::Link(_) | NodeValue::Image(_)
        )
    })
}

/// Return `true` if raw HTML `literal` is an HTML comment.
fn is_comment(literal: &str) -> bool {
    literal.trim().starts_with("<!--")
}

/// Return `true` if `literal` is a single self-closing `PascalCase` tag (such
/// as `<TicketBoard />`).
fn is_component(literal: &str) -> bool {
    let Some(inner) = literal
        .trim()
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix("/>"))
    else {
        return false;
    };
    let name_size = inner
        .find(|char_: char| !char_.is_ascii_alphanumeric())
        .unwrap_or(inner.len());
    let (name, attributes) = inner.split_at(name_size);

    name.starts_with(|char_: char| char_.is_ascii_uppercase())
        && (attributes.is_empty() || attributes.starts_with(char::is_whitespace))
        && !attributes.contains(['<', '>'])
}

/// Write the opening or closing heading tag for `level`, attaching any
/// configured anchor `id` and `VitePress` permalink.
fn heading_tag(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    level: u8,
    entering: bool,
) -> fmt::Result {
    let document = context.user;
    // comrak source positions are 1-based; anchor keys are 0-based.
    let line = node.data().sourcepos.start.line.saturating_sub(1);
    let id = document.options.anchors.get(&line);
    let vitepress = document.vitepress();

    if !entering {
        if let Some(id) = id.filter(|_| vitepress) {
            context.write_str(" <a class=\"header-anchor\" href=\"#")?;
            context.escape(id)?;
            context.write_str("\" aria-label=\"Permalink to \u{201c}")?;
            context.escape(heading_title(document, node).trim())?;
            context.write_str("\u{201d}\">&#8203;</a>")?;
        }
        return writeln!(context, "</h{level}>");
    }

    context.cr()?;
    write!(context, "<h{level}")?;
    if let Some(id) = id {
        context.write_str(" id=\"")?;
        context.escape(id)?;
        context.write_str("\"")?;
        if vitepress {
            context.write_str(" tabindex=\"-1\"")?;
        }
    }
    context.write_str(">")
}

/// Collect the plain text and code span content of `heading`, excluding
/// [`Options::omit`] ranges.
fn heading_title(document: &Document<'_>, heading: Node<'_>) -> String {
    let text = document.lines.text();
    let mut title = String::new();
    for node in heading.descendants() {
        let data = node.data();
        match &data.value {
            NodeValue::Text(literal) => {
                let cell = document.cell_start(node);
                match range::inline(&document.lines, data.sourcepos, cell, literal) {
                    Some(range) => {
                        for kept in without(text, range, &document.options.omit) {
                            title.push_str(&text[kept]);
                        }
                    }
                    None => title.push_str(literal),
                }
            }
            NodeValue::Code(code) => title.push_str(&code.literal),
            _ => {}
        }
    }

    title
}

/// Write the literal of a text or raw HTML node.
fn inline(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    literal: &str,
    entering: bool,
) -> fmt::Result {
    if !entering {
        return Ok(());
    }

    let document = context.user;
    let lines = &document.lines;
    let cell = document.cell_start(node);
    let Some(range) = range::inline(lines, node.data().sourcepos, cell, literal) else {
        return document.spans().unmapped(context, literal);
    };

    for piece in pieces(document, range, !in_link(node)) {
        let Some(href) = piece.href else {
            document
                .spans()
                .source(context, lines.text(), piece.range, cell.is_some())?;
            continue;
        };

        context.write_str("<a href=\"")?;
        context.escape(href)?;
        context.write_str("\">")?;
        document
            .spans()
            .source(context, lines.text(), piece.range, cell.is_some())?;
        context.write_str("</a>")?;
    }

    Ok(())
}

/// Write a code span, replacing each line ending in its content with an
/// unmapped space.
///
/// If an entry in [`Options::links`] spans the entire code span content, wrap
/// the `<code>` element in that link.
fn code_span(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    code: &NodeCode,
    entering: bool,
) -> fmt::Result {
    if !entering {
        return Ok(());
    }

    let document = context.user;
    let lines = &document.lines;
    let cell = document.cell_start(node);
    let position = node.data().sourcepos;
    let segments = range::code_span(lines, position, cell, code).or_else(|| {
        // Standard table cells are single-line; only non-cell or re-parsed
        // multi-line cells need per-line fallback.
        (cell.is_none() || document.inline)
            .then(|| range::code_span_by_line(lines, position, code, cell.is_some()))
            .flatten()
    });
    let href = segments
        .as_deref()
        .and_then(|segments| code_link(document, node, segments));

    if let Some(href) = href {
        context.write_str("<a href=\"")?;
        context.escape(href)?;
        context.write_str("\">")?;
    }
    context.write_str("<code>")?;
    match segments {
        Some(segments) => {
            for (index, segment) in segments.into_iter().enumerate() {
                if index > 0 {
                    context.write_str(" ")?;
                }
                document
                    .spans()
                    .source(context, lines.text(), segment, cell.is_some())?;
            }
        }
        None => document.spans().unmapped(context, &code.literal)?,
    }
    context.write_str("</code>")?;
    if href.is_some() {
        context.write_str("</a>")?;
    }

    Ok(())
}

/// Return the `href` from [`Options::links`] that matches the trimmed content
/// range of code span `node`, if any.
fn code_link<'a>(
    document: &Document<'a>,
    node: Node<'_>,
    segments: &[Range<usize>],
) -> Option<&'a str> {
    let options = document.options;
    if options.links.is_empty() || in_link(node) {
        return None;
    }

    // Match from the first non-whitespace byte of the first line to the last
    // non-whitespace byte of the last line, spanning any internal line break.
    let text = document.lines.text();
    let (first, last) = (segments.first()?, segments.last()?);
    let start = first.start + (text[first.clone()].len() - text[first.clone()].trim_start().len());
    let range = start..last.start + text[last.clone()].trim_end().len();

    options
        .links
        .iter()
        .find(|link| link.range == range)
        .map(|link| link.href.as_str())
}

/// Write a code block, syntax-highlighting tokens when the fence specifies a
/// known language.
fn code_block(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    block: &NodeCodeBlock,
    entering: bool,
) -> fmt::Result {
    if !entering {
        return Ok(());
    }

    let document = context.user;
    let language = block.info.split_ascii_whitespace().next();
    context.cr()?;
    if document.vitepress() {
        context.write_str("<div class=\"language-")?;
        context.escape(language.unwrap_or_default())?;
        context.write_str(concat!(
            "\" dir=\"ltr\">",
            "<button title=\"Copy code\" data-copied=\"Copied\" class=\"copy\"></button>",
            "<span class=\"lang\">",
        ))?;
        context.escape(language.unwrap_or_default())?;
        context.write_str("</span><pre tabindex=\"0\" dir=\"ltr\"><code")?;
    } else {
        context.write_str("<pre><code")?;
    }
    let mut code = language.and_then(Highlighter::new);
    if let Some(language) = language {
        context.write_str(" class=\"language-")?;
        context.escape(language)?;
        if code.is_some() {
            context.write_str(" hl")?;
        }
        context.write_str("\"")?;
    }
    context.write_str(">")?;

    // A fenced block's content starts on the line after its opening fence.
    let first = node.data().sourcepos.start.line + usize::from(block.fenced);
    block_lines(context, document, first, &block.literal, code.as_mut())?;
    context.write_str("</code></pre>")?;
    if document.vitepress() {
        context.write_str("</div>")?;
    }
    context.lf()
}

/// Write a raw HTML block as escaped `<pre>` text, omitting comments and
/// converting `PascalCase` component tags to comments under
/// [`Markup::VitePress`].
fn html_block(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    block: &NodeHtmlBlock,
    entering: bool,
) -> fmt::Result {
    if !entering {
        return Ok(());
    }

    let document = context.user;
    if document.vitepress() && is_comment(&block.literal) {
        return Ok(());
    }
    if document.vitepress() && is_component(&block.literal) {
        context.cr()?;
        context.write_str("<!--component ")?;
        context.escape(block.literal.trim())?;
        context.write_str("-->")?;
        return context.lf();
    }

    context.cr()?;
    context.write_str("<pre>")?;
    block_lines(
        context,
        document,
        node.data().sourcepos.start.line,
        &block.literal,
        None,
    )?;
    context.write_str("</pre>")?;
    context.lf()
}

/// Write each line of `literal` starting at 1-based source line `first`,
/// emitting syntax-highlighted token spans when `highlighter` is provided.
fn block_lines(
    out: &mut dyn fmt::Write,
    document: &Document<'_>,
    first: usize,
    literal: &str,
    mut highlighter: Option<&mut Highlighter>,
) -> fmt::Result {
    let lines = &document.lines;
    let spans = document.spans();
    for (index, (content, ending)) in split_lines(literal).into_iter().enumerate() {
        // Advance the highlighter even for unmapped lines so multi-line state
        // (such as block comments or strings) stays synchronized.
        let tokens: Vec<Token> = highlighter
            .as_deref_mut()
            .map_or_default(|highlighter| highlighter.highlight_line(content));
        match range::block_line(lines, first + index, content) {
            Some(range) if !tokens.is_empty() => {
                spans.highlighted(out, lines.text(), range, &tokens)?;
            }
            Some(range) => spans.mapped(out, lines.text(), range)?,
            None => spans.unmapped(out, content)?,
        }
        out.write_str(ending)?;
    }

    Ok(())
}

/// Write a GitHub alert block with its title wrapped in a span.
fn alert_block(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    alert: &NodeAlert,
    entering: bool,
) -> fmt::Result {
    if !entering {
        context.cr()?;
        context.write_str("</div>")?;
        return context.lf();
    }

    let document = context.user;
    let kind = alert.alert_type.default_title();
    context.cr()?;
    if document.vitepress() {
        write!(
            context,
            "<div class=\"{} custom-block github-alert\">",
            kind.to_lowercase()
        )?;
        context.lf()?;
        context.write_str("<p class=\"custom-block-title\">")?;
        alert_title(
            context,
            document,
            node.data().sourcepos.start,
            alert,
            &kind.to_uppercase(),
        )?;
    } else {
        write!(
            context,
            "<div class=\"markdown-alert {}\">",
            alert.alert_type.css_class()
        )?;
        context.lf()?;
        context.write_str("<p class=\"markdown-alert-title\">")?;
        alert_title(context, document, node.data().sourcepos.start, alert, kind)?;
    }
    context.write_str("</p>")?;
    context.lf()
}

/// Write an alert's explicit title as a mapped span, or `default` as an atom
/// span covering the `[!KIND]` marker.
fn alert_title(
    out: &mut dyn fmt::Write,
    document: &Document<'_>,
    start: LineColumn,
    alert: &NodeAlert,
    default: &str,
) -> fmt::Result {
    let lines = &document.lines;
    let spans = document.spans();
    let Some(title) = &alert.title else {
        return match range::alert_marker(lines, start, alert.alert_type) {
            Some(marker) => spans.atom(out, marker, default),
            None => spans.unmapped(out, default),
        };
    };

    match range::alert_title(lines, start, title) {
        Some(range) => spans.mapped(out, lines.text(), range),
        None => spans.unmapped(out, title),
    }
}

/// Write the opening or closing `<li>` tag for `item`, placing the checkbox
/// inline unless it belongs inside the item's first `<p>`.
fn task_item(
    context: &mut Context<'_, '_, &Document<'_>>,
    item: Node<'_>,
    entering: bool,
) -> fmt::Result {
    if !entering {
        context.write_str("</li>")?;
        return context.lf();
    }

    context.cr()?;
    context.write_str("<li class=\"task-list-item\">")?;
    if checkbox_in_paragraph(item) {
        return Ok(());
    }

    checkbox(context, item)
}

/// Write the `<input type="checkbox">` for task-list `item` followed by a
/// space.
fn checkbox(context: &mut Context<'_, '_, &Document<'_>>, item: Node<'_>) -> fmt::Result {
    let document = context.user;
    let checked =
        matches!(item.data().value, NodeValue::TaskItem(ref task) if task.symbol.is_some());
    // comrak source positions are 1-based; checklist keys are 0-based.
    let line = item.data().sourcepos.start.line.saturating_sub(1);

    context.write_str("<input type=\"checkbox\" class=\"task-list-item-checkbox\" disabled")?;
    if checked {
        context.write_str(" checked")?;
    }
    if let Some(text) = document.options.checklist.get(&line) {
        context.write_str(" data-checklist-item=\"")?;
        context.escape(text)?;
        context.write_str("\"")?;
    }
    context.write_str("> ")
}

/// Return `true` when `item` belongs to a loose list and starts with a
/// paragraph, so its checkbox must be placed inside `<p>` rather than before
/// it.
fn checkbox_in_paragraph(item: Node<'_>) -> bool {
    let loose = item
        .parent()
        .is_some_and(|list| matches!(list.data().value, NodeValue::List(ref list) if !list.tight));
    let paragraph = item
        .first_child()
        .is_some_and(|child| matches!(child.data().value, NodeValue::Paragraph));

    loose && paragraph
}

/// Return `true` if `paragraph` is the first child of a loose task-list item
/// and should contain its checkbox.
fn opens_loose_task_item(paragraph: Node<'_>) -> bool {
    paragraph.previous_sibling().is_none()
        && paragraph.parent().is_some_and(|item| {
            matches!(item.data().value, NodeValue::TaskItem(_)) && checkbox_in_paragraph(item)
        })
}

#[cfg(test)]
#[path = "formatter_tests.rs"]
mod tests;
