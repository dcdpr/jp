//! Rejoin table rows wrapped across multiple source lines.
//!
//! [`wrapped_row`] implements [`Options::join_wrapped_rows`].
//! A table body row whose first cell is empty continues the preceding row.
//! Cells in the same column are combined line by line and re-parsed as inline
//! Markdown so markup split across lines (such as code spans) stays intact.
//!
//! [`Options::join_wrapped_rows`]: crate::Options::join_wrapped_rows

use std::{
    cell::{OnceCell, RefCell},
    fmt::{self, Write as _},
    iter,
    ops::{Range, RangeInclusive},
};

use comrak::{
    Arena,
    html::{ChildRendering, Context, format_document_with_formatter},
    nodes::{Node, NodeValue, TableAlignment},
    options::Plugins,
    parse_document,
};

use super::{Document, format_node};
use crate::{position::Lines, range::ESCAPED_PIPE};

/// Leading spaces that start an indented code block in CommonMark.
const CODE_INDENT: usize = 4;

/// Format `node` if it starts or continues a wrapped table body row.
///
/// Leading rows absorb their continuation rows and render as a single `<tr>`.
/// Continuation rows are skipped.
/// Returns `None` for all other nodes.
pub(super) fn wrapped_row(
    context: &mut Context<'_, '_, &Document<'_>>,
    node: Node<'_>,
    entering: bool,
) -> Result<Option<ChildRendering>, fmt::Error> {
    if !is_body_row(node) {
        return Ok(None);
    }
    if continues(node) {
        return Ok(Some(ChildRendering::Skip));
    }
    let lines: Vec<Node<'_>> = iter::once(node)
        .chain(
            node.following_siblings()
                .skip(1)
                .take_while(|row| continues(row)),
        )
        .collect();
    if lines.len() == 1 {
        return Ok(None);
    }

    if !entering {
        context.cr()?;
        context.write_str("</tr>")?;
        return Ok(Some(ChildRendering::Skip));
    }

    context.cr()?;
    // Emit `<tbody>` before the first body row, matching comrak's default
    // formatter.
    if node.previous_sibling().is_some_and(|row| !is_body_row(row)) {
        context.write_str("<tbody>")?;
        context.lf()?;
    }
    context.write_str("<tr>")?;
    let alignments = alignments(node);
    let row_cells: Vec<Vec<Range<usize>>> =
        lines.iter().map(|line| cells(context.user, line)).collect();
    for column in 0..node.children().count() {
        context.cr()?;
        context.write_str(match alignments.get(column) {
            Some(TableAlignment::Left) => "<td align=\"left\">",
            Some(TableAlignment::Right) => "<td align=\"right\">",
            Some(TableAlignment::Center) => "<td align=\"center\">",
            Some(TableAlignment::None) | None => "<td>",
        })?;
        let pieces: Vec<Range<usize>> = row_cells
            .iter()
            .filter_map(|cells| cells.get(column))
            .filter(|cell| !cell.is_empty())
            .cloned()
            .collect();
        cell_content(context, node, &pieces)?;
        context.write_str("</td>")?;
    }

    Ok(Some(ChildRendering::Skip))
}

fn is_body_row(node: Node<'_>) -> bool {
    matches!(node.data().value, NodeValue::TableRow(false))
}

/// Return `true` if `row` is a non-first table body row with an empty first
/// cell.
fn continues(row: Node<'_>) -> bool {
    is_body_row(row)
        && row.previous_sibling().is_some_and(is_body_row)
        && row
            .first_child()
            .is_some_and(|cell| cell.first_child().is_none())
}

/// Return the column alignments of the table enclosing `row`.
fn alignments(row: Node<'_>) -> Vec<TableAlignment> {
    row.parent()
        .and_then(|table| match table.data().value {
            NodeValue::Table(ref table) => Some(table.alignments.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Return the trimmed source byte range of each cell in `row` (empty for blank
/// cells).
///
/// Splits the row directly on unescaped `|` characters because comrak counts
/// `\|` as one column in cell positions.
fn cells(document: &Document<'_>, row: Node<'_>) -> Vec<Range<usize>> {
    let position = row.data().sourcepos.start;
    let text = document.lines.text();
    let row_text = document.lines.line_range(position.line).and_then(|line| {
        let start = line.start + position.column.checked_sub(1)?;
        Some((start, text.get(start..line.end)?))
    });
    let Some((start, row_text)) = row_text else {
        return vec![];
    };

    let bytes = row_text.as_bytes();
    let mut cells = vec![];
    let mut from = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if *byte == b'|' && (at == 0 || bytes[at - 1] != b'\\') {
            cells.push(from..at);
            from = at + 1;
        }
    }
    cells.push(from..row_text.len());

    // Discard empty slices created by leading and trailing pipe delimiters.
    let blank = |cell: &Range<usize>| row_text[cell.clone()].trim().is_empty();
    if cells.len() > 1 && cells.last().is_some_and(blank) {
        cells.pop();
    }
    if cells.len() > 1 && cells.first().is_some_and(blank) && row_text.starts_with('|') {
        cells.remove(0);
    }

    cells
        .into_iter()
        .map(|cell| {
            let content = &row_text[cell.clone()];
            let from = start + cell.start + (content.len() - content.trim_start().len());

            from..from + content.trim().len()
        })
        .collect()
}

/// Extract link reference definition lines (`[label]: destination`) from the
/// document parsed into `root`, skipping lines inside code blocks.
///
/// Scans the remaining lines independently, so multi-line link titles are
/// omitted.
fn definitions(lines: &Lines<'_>, root: Node<'_>) -> String {
    let text = lines.text();
    let code: Vec<RangeInclusive<usize>> = root
        .descendants()
        .filter(|node| matches!(node.data().value, NodeValue::CodeBlock(_)))
        .map(|node| {
            let position = node.data().sourcepos;
            position.start.line..=position.end.line
        })
        .collect();

    (1..)
        .map_while(|line| Some((line, lines.line_range(line)?)))
        .filter(|(line, _)| !code.iter().any(|block| block.contains(line)))
        .filter_map(|(_, range)| text.get(range))
        .filter(|line| {
            let indent = line.len() - line.trim_start_matches(' ').len();
            let label = line.trim_start_matches(' ').strip_prefix('[');

            indent < CODE_INDENT
                && label.is_some_and(|label| !label.starts_with(['^', ']']) && label.contains("]:"))
        })
        .flat_map(|line| [line, "\n"])
        .collect()
}

/// Render a merged table cell of `row` from its source line slices `pieces`.
///
/// Parses the combined lines as a single paragraph.
/// If the combined lines parse as another block construct (such as a list),
/// falls back to rendering each slice as plain text.
fn cell_content(
    context: &mut Context<'_, '_, &Document<'_>>,
    row: Node<'_>,
    pieces: &[Range<usize>],
) -> fmt::Result {
    let document = context.user;
    let text = document.lines.text();
    // GFM unescapes `\|` inside table cells before parsing inline Markdown.
    let mut joined = pieces
        .iter()
        .map(|piece| text[piece.clone()].replace(ESCAPED_PIPE, "|"))
        .collect::<Vec<_>>()
        .join("\n");
    // Append document link reference definitions so reference links resolve.
    joined.push_str("\n\n");
    joined.push_str(document.definitions.get_or_init(|| {
        let root = row.ancestors().last().unwrap_or(row);
        definitions(&document.lines, root)
    }));

    let arena = Arena::new();
    let root = parse_document(&arena, &joined, context.options);
    let paragraph = root.first_child().is_some_and(|only| {
        only.next_sibling().is_none() && matches!(only.data().value, NodeValue::Paragraph)
    });
    if !paragraph {
        for (index, piece) in pieces.iter().enumerate() {
            if index > 0 {
                context.write_str(" ")?;
            }
            document
                .spans()
                .source(context, text, piece.clone(), true)?;
        }
        return Ok(());
    }

    // Map each re-parsed line back to its original byte range in `text`.
    let cell = Document {
        lines: Lines::from_ranges(text, pieces.to_vec()),
        options: document.options,
        fragment: None,
        marked: RefCell::new(vec![]),
        inline: true,
        definitions: OnceCell::new(),
    };
    let mut html = String::new();
    format_document_with_formatter(
        root,
        context.options,
        &mut html,
        &Plugins::default(),
        format_node,
        &cell,
    )?;

    context.write_str(&html)
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
