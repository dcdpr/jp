//! ANSI-aware table formatting for terminal output.
//!
//! This module renders comrak `Table` AST nodes as aligned, padded tables.
//! It handles ANSI escape sequences in cell content correctly by computing
//! visual width (ignoring invisible escape bytes) for padding calculations.
//!
//! A table is drawn on one of two [`Grid`]s: as a markdown table, with pipes
//! and column alignment markers, or as a box with a line around every cell.
//! Both give a cell the same width, so a cell wraps at the same place in each.
//!
//! Column widths are fitted to the width available on the output line: a table
//! that fits keeps its natural widths, and one that does not has its widest
//! columns narrowed until the whole table fits.
//! Cell content that exceeds its fitted column width is word-wrapped across
//! multiple visual lines, preserving ANSI formatting state across line breaks.
//! Every second body row can be striped, drawn on its own background and with
//! its own border style, so a row wrapped over several lines reads as one row
//! instead of several.
//! Stripes change only colors and text attributes, so a table copied out of the
//! terminal has the same characters either way.
//!
//! # Usage
//!
//! Called from the terminal renderer when it encounters a `Table` node.
//! The renderer passes the table node and the number of columns available, and
//! receives the formatted lines, each with the style its row is written in.

use std::{borrow::Cow, cmp::min};

use comrak::nodes::{NodeValue, TableAlignment};
use jp_term::{
    ansi::{self, AnsiState, RESET, Segment},
    background::{BackgroundFill, DefaultBackground},
    osc::{self, HYPERLINK_END, HYPERLINK_PREFIX},
};
use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr as _;

use crate::{
    preset,
    render::{RenderOptions, TerminalFormatter},
    style::{Color, ElementColor, Stripe, Style},
};

/// Type alias for comrak AST node references.
type Node<'a> = &'a comrak::nodes::AstNode<'a>;

/// Minimum visual width for a table column.
///
/// Keeps the separator row (`---`) readable when the available width forces the
/// narrowest possible layout.
const MIN_COLUMN_WIDTH: usize = 3;

/// Visual width a column delimiter takes with the space on either side of it.
const COLUMN_CHROME: usize = 3;

/// Position of a horizontal border line in a boxed table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// Above the first row.
    Top,
    /// Between two rows.
    Between,
    /// Below the last row.
    Bottom,
}

impl Edge {
    /// Return the `(left, middle, right)` box-drawing characters for this edge.
    const fn joints(self) -> (char, char, char) {
        match self {
            Self::Top => ('┌', '┬', '┐'),
            Self::Between => ('├', '┼', '┤'),
            Self::Bottom => ('└', '┴', '┘'),
        }
    }
}

/// How a table's grid is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grid {
    /// As a markdown table: a `|` on either side of every cell, and a row of
    /// dashes under the header that carries the column alignment markers.
    Pipes,

    /// As a box: a `│` on either side of every cell, and a line above the
    /// table, between every two rows, and below the table.
    ///
    /// A row wrapped over several lines needs no mark, since the line below it
    /// shows where it ends.
    Box,
}

impl Grid {
    /// Visual width the grid adds to a row of `count` cells: one delimiter per
    /// column plus the closing delimiter.
    ///
    /// Identical for both grids so cells wrap at the same width in each.
    const fn chrome(count: usize) -> usize {
        count * COLUMN_CHROME + 1
    }

    /// One line of a row, from the padded content of its cells.
    ///
    /// `border` is the pair of escapes that opens and closes the style of the
    /// grid's own characters.
    fn row(self, cells: &[String], border: &(String, String)) -> String {
        let (open, close) = border;
        let glyph = match self {
            Self::Pipes => '|',
            Self::Box => '│',
        };
        let bar = format!("{open}{glyph}{close}");

        format!("{bar} {} {bar}", cells.join(&format!(" {bar} ")))
    }

    /// Format a horizontal box-drawing border for `edge` and `widths`.
    fn edge(widths: &[usize], edge: Edge, border: &(String, String)) -> String {
        let (start, junction, end) = edge.joints();
        let columns: Vec<String> = widths.iter().map(|&width| "─".repeat(width + 2)).collect();
        let (open, close) = border;

        format!(
            "{open}{start}{}{end}{close}",
            columns.join(&junction.to_string())
        )
    }

    /// The row of dashes under the header of a markdown table, for columns of
    /// `widths`, carrying the column alignment markers.
    fn alignment_row(
        widths: &[usize],
        alignments: &[TableAlignment],
        border: &(String, String),
    ) -> String {
        let columns: String = widths
            .iter()
            .enumerate()
            .map(|(col, &width)| {
                match alignments.get(col).copied().unwrap_or(TableAlignment::None) {
                    TableAlignment::Left => format!(":{}|", "-".repeat(width + 1)),
                    TableAlignment::Right => format!("{}:|", "-".repeat(width + 1)),
                    TableAlignment::Center => format!(":{}:|", "-".repeat(width)),
                    TableAlignment::None => format!("{}|", "-".repeat(width + 2)),
                }
            })
            .collect();

        let (open, close) = border;
        format!("{open}|{columns}{close}")
    }
}

/// Marks a header cell truncated to fit its column.
const TRUNCATION_MARKER: char = '…';

/// How many clusters past the limit to keep measuring for a sequence that
/// narrows back under it.
///
/// Every width-collapsing rule in `unicode-width` reduces a run of two or three
/// clusters, so a prefix that has overshot recovers within a cluster or two if
/// it recovers at all.
/// Probing a bounded distance keeps a long cell from turning the scan
/// quadratic.
const MAX_LIGATURE_PROBES: usize = 8;

/// Options for table formatting.
pub struct TableOptions {
    /// Upper bound on the visual width of any single column.
    ///
    /// Cells exceeding this width are word-wrapped across multiple rows.
    /// `0` means unbounded.
    /// A column can still end up narrower than this, when the table would
    /// otherwise not fit the available width.
    pub max_column_width: usize,
}

impl TableOptions {
    /// Create a new `TableOptions` with the given column width.
    pub const fn new(max_column_width: usize) -> Self {
        Self { max_column_width }
    }
}

/// One line of a formatted table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableLine {
    /// The line's borders and cells, with their escapes, without a line break.
    pub text: String,

    /// The style a line of a striped row is written in.
    ///
    /// The escapes in `text` return to the attributes under the table with this
    /// style applied, so the line is written while the style is active.
    pub row_style: Option<Style>,
}

impl TableLine {
    /// A line drawn on the background under the table.
    const fn plain(text: String) -> Self {
        Self {
            text,
            row_style: None,
        }
    }
}

/// How the striped rows of a table are drawn.
struct StripedRow {
    /// The background the row's cells are rendered on, or `None` for the
    /// terminal's own.
    background: Option<Color>,

    /// The style that sets the row's background.
    style: Style,

    /// The attributes every line of the row starts from and returns to.
    base: AnsiState,

    /// The pair of escapes that opens and closes the style of the row's border.
    border: (String, String),
}

impl StripedRow {
    /// Resolve the striped row style of `options` for a table that sits on
    /// `on_default`, whose background is `under`.
    ///
    /// Without a configured stripe color, the row is drawn on a shade of the
    /// background the table sits on: `under`, or else the terminal's own.
    /// When that background is unknown or cannot be shaded, the row keeps it,
    /// and its border takes the fallback color instead, unless a stripe border
    /// is configured.
    fn new(options: RenderOptions<'_>, on_default: &AnsiState, under: Option<Color>) -> Self {
        let table = &options.style_sheet.table;
        let (background, unshaded) = match table.stripe_background {
            Some(ElementColor::Color(color)) => (Some(color), false),
            Some(ElementColor::Default) => (None, false),
            Some(ElementColor::Inherit) => (under, false),
            None => under
                .or(options.terminal_background)
                .and_then(preset::stripe_bg)
                .map_or((under, true), |shade| (Some(shade), false)),
        };
        let stripe_border = if unshaded && table.stripe_border == Style::default() {
            preset::stripe_fallback_border()
        } else {
            table.stripe_border
        };
        let style = Style {
            bg: Some(background.map_or(ElementColor::Default, ElementColor::Color)),
            ..Style::default()
        };
        let mut base = on_default.clone();
        style.apply(&mut base);
        let border = table.border.overlay(stripe_border).escapes_from(&base);

        Self {
            background,
            style,
            base,
            border,
        }
    }
}

/// Whether the table of `rows`, laid out in `widths` on `grid`, has its every
/// second body row striped.
fn is_striped(
    stripe: Option<Stripe>,
    grid: Grid,
    rows: &[Vec<RenderedCell<'_>>],
    widths: &[usize],
) -> bool {
    match stripe {
        Some(Stripe::Always) => true,
        // A cell wraps exactly when it is wider than its column. The header is
        // left out: it is truncated in a markdown table, not wrapped.
        Some(Stripe::Auto) => {
            grid == Grid::Pipes
                && rows.iter().skip(1).any(|row| {
                    row.iter()
                        .zip(widths)
                        .any(|(cell, &width)| ansi::visual_width(&cell.rendered) > width)
                })
        }
        Some(Stripe::Off) | None => false,
    }
}

/// Format a comrak `Table` node into aligned, ANSI-styled lines.
///
/// `budget` is the number of visual columns available for the rendered table,
/// borders included; `None` means unbounded.
/// No rendered line exceeds it unless the table has too many columns to fit
/// even at [`MIN_COLUMN_WIDTH`].
///
/// Returns `None` if the node isn't a valid table structure.
///
/// The function:
///
/// 1. Walks the table's children to extract rows and cells.
/// 2. Renders each cell's inline content using the terminal renderer (with
///    `width: 0` to disable wrapping inside cells).
/// 3. Computes natural visual column widths (ignoring ANSI bytes) and fits them
///    to `budget`.
/// 4. Word-wraps cells that exceed their fitted column width.
///    In a markdown table, the header is truncated rather than wrapped.
/// 5. Stripes every second body row, when the table's style asks for it.
/// 6. Pads and aligns cells according to the table's alignment markers.
pub fn format_table(
    node: Node<'_>,
    options: RenderOptions<'_>,
    budget: Option<usize>,
) -> Option<Vec<TableLine>> {
    let (alignments, rows) = extract_table(node, options)?;
    let grid = if options.markup.table.is_source() {
        Grid::Pipes
    } else {
        Grid::Box
    };
    // The border sits on the default background, so returning from its style
    // returns to that background rather than to none.
    let on_default = AnsiState {
        background: options.default_background.map(DefaultBackground::param),
        ..AnsiState::default()
    };
    let border = options.style_sheet.table.border.escapes_from(&on_default);

    // Compute the width each column would take if nothing constrained it.
    let num_cols = alignments.len();
    let mut natural = vec![0_usize; num_cols];

    for row in &rows {
        for (col, cell) in row.iter().enumerate() {
            if col < num_cols {
                let vw = ansi::visual_width(&cell.rendered);
                natural[col] = natural[col].max(vw);
            }
        }
    }

    let col_widths = fit_columns(&natural, options.table_options.max_column_width, budget);
    let under = options.default_background.map(|bg| bg.color);
    let striped = is_striped(options.style_sheet.table.stripe, grid, &rows, &col_widths)
        .then(|| StripedRow::new(options, &on_default, under));
    let lone_body_row = rows.len() == 2;

    // Render the table.
    let mut out = Vec::new();
    if grid == Grid::Box {
        let top = Grid::edge(&col_widths, Edge::Top, &border);
        out.push(TableLine::plain(top));
    }

    for (row_idx, row) in rows.iter().enumerate() {
        let is_header = row_idx == 0;

        // The second, fourth, and every other even body row. The header is row
        // zero, so those are the even rows past it. A lone body row has no
        // second row to stand apart from, so it takes the stripe itself.
        let stripe = striped
            .as_ref()
            .filter(|_| !is_header && (lone_body_row || row_idx.is_multiple_of(2)));
        let (base, row_border, row_style) = stripe.map_or((&on_default, &border, None), |s| {
            (&s.base, &s.border, Some(s.style))
        });

        // A striped row's cells are rendered again on the stripe, so an inline
        // element in a cell returns to the stripe rather than to the background
        // under the table. Escapes take no columns, so the cells keep the
        // widths the layout was computed from.
        let contents: Vec<Cow<'_, str>> = (0..num_cols)
            .map(|col| match (row.get(col), stripe) {
                (Some(cell), Some(stripe)) => {
                    Cow::Owned(render_cell_content(cell.node, options, stripe.background))
                }
                (Some(cell), None) => Cow::Borrowed(cell.rendered.as_str()),
                (None, _) => Cow::Borrowed(""),
            })
            .collect();

        // Wrap each cell's content into lines that fit the column width. The
        // header of a markdown table is truncated to a single line instead:
        // wrapping it would push the separator off the second line, and a
        // markdown parser reading this output then promotes the header's own
        // tail to the header row.
        let wrapped: Vec<Vec<String>> = contents
            .iter()
            .enumerate()
            .map(|(col, content)| {
                if is_header && grid == Grid::Pipes {
                    vec![truncate_to_visual_width(content, col_widths[col])]
                } else {
                    wrap_to_visual_width(content, col_widths[col])
                }
            })
            .collect();

        let max_lines = wrapped.iter().map(Vec::len).max().unwrap_or(1);

        for line_idx in 0..max_lines {
            let cells: Vec<String> = wrapped
                .iter()
                .enumerate()
                .map(|(col, col_lines)| {
                    let align = alignments.get(col).copied().unwrap_or(TableAlignment::None);
                    let content = col_lines.get(line_idx).map_or("", String::as_str);
                    pad_cell(&restore_after(content, base), col_widths[col], align)
                })
                .collect();

            out.push(TableLine {
                text: grid.row(&cells, row_border),
                row_style,
            });
        }

        let last = row_idx + 1 == rows.len();
        match grid {
            Grid::Pipes if is_header => {
                let alignment_row = Grid::alignment_row(&col_widths, &alignments, &border);
                out.push(TableLine::plain(alignment_row));
            }
            Grid::Pipes => {}
            Grid::Box => {
                let edge = if last { Edge::Bottom } else { Edge::Between };
                out.push(TableLine::plain(Grid::edge(&col_widths, edge, &border)));
            }
        }
    }

    Some(out)
}

/// Append SGR escapes after `content` to restore `base`.
///
/// Truncated or wrapped cell fragments end with a full reset that clears the
/// table's background; restoring `base` keeps the cell padding and following
/// border shaded.
fn restore_after(content: &str, base: &AnsiState) -> String {
    let mut after = base.clone();
    after.update_from_str(content);

    format!("{content}{}", after.transition_to(base))
}

/// Fit natural column widths into `budget` visual columns.
///
/// Each width is first clamped to `max_column_width` (`0` = unbounded) and
/// raised to [`MIN_COLUMN_WIDTH`]. If the result fits `budget` (`None` =
/// unbounded), it is returned as-is.
///
/// Otherwise the budget is distributed max-min fair: every column that asks for
/// no more than an equal share keeps its full width and donates the remainder
/// to the columns that want more, repeatedly, until only columns wider than the
/// share are left.
/// So a table of four short columns and one prose column spends the surplus on
/// the prose column instead of narrowing all five to the same width.
///
/// A table with more columns than `budget` can hold at [`MIN_COLUMN_WIDTH`] is
/// laid out at that minimum and overflows: no distribution can save it, and a
/// one-character column is less useful than an overflowing table.
/// `Some(0)` — a known budget with nothing left over, such as a table nested
/// so deeply that its prefix consumes the terminal — is that same minimum
/// layout, not an unbounded one.
fn fit_columns(natural: &[usize], max_column_width: usize, budget: Option<usize>) -> Vec<usize> {
    let count = natural.len();
    let mut widths: Vec<usize> = natural
        .iter()
        .map(|&w| {
            let capped = if max_column_width > 0 {
                min(w, max_column_width)
            } else {
                w
            };
            capped.max(MIN_COLUMN_WIDTH)
        })
        .collect();

    let Some(budget) = budget else {
        return widths;
    };

    let content_budget = budget.saturating_sub(Grid::chrome(count));
    if widths.iter().sum::<usize>() <= content_budget {
        return widths;
    }

    let mut flexible = vec![true; count];
    let mut remaining_budget = content_budget;
    let mut remaining_cols = count;

    // Settle the columns that fit within an equal share, freeing their surplus
    // for the rest. Each pass raises the share, so it terminates once no column
    // settles.
    while remaining_cols > 0 {
        let share = remaining_budget / remaining_cols;
        let mut settled = false;
        for col in 0..count {
            if !flexible[col] || widths[col] > share {
                continue;
            }
            flexible[col] = false;
            remaining_budget -= widths[col];
            remaining_cols -= 1;
            settled = true;
        }
        if !settled {
            break;
        }
    }

    if let Some(share) = remaining_budget.checked_div(remaining_cols) {
        // Hand the division remainder to the leftmost flexible columns, so the
        // layout is deterministic and spends the whole budget.
        let mut extra = remaining_budget % remaining_cols;
        for col in 0..count {
            if !flexible[col] {
                continue;
            }
            let bonus = usize::from(extra > 0);
            extra -= bonus;
            widths[col] = (share + bonus).max(MIN_COLUMN_WIDTH);
        }
    }

    widths
}

/// A rendered table cell.
struct RenderedCell<'a> {
    /// The cell's node, for rendering it again on another background.
    node: Node<'a>,

    /// The cell content with ANSI escapes included, rendered on the background
    /// under the table.
    rendered: String,
}

/// Extract the table structure from a `Table` AST node.
///
/// Returns the alignment list and a 2D vector of rendered cells.
fn extract_table<'a>(
    node: Node<'a>,
    options: RenderOptions<'_>,
) -> Option<(Vec<TableAlignment>, Vec<Vec<RenderedCell<'a>>>)> {
    let alignments = match node.data().value {
        NodeValue::Table(ref nt) => nt.alignments.clone(),
        _ => return None,
    };

    let under = options.default_background.map(|bg| bg.color);
    let mut rows: Vec<Vec<RenderedCell<'a>>> = Vec::new();

    for row_node in node.children() {
        if !matches!(row_node.data().value, NodeValue::TableRow(..)) {
            continue;
        }

        let mut cells = Vec::new();
        for cell_node in row_node.children() {
            if !matches!(cell_node.data().value, NodeValue::TableCell) {
                continue;
            }

            let rendered = render_cell_content(cell_node, options, under);
            cells.push(RenderedCell {
                node: cell_node,
                rendered,
            });
        }
        rows.push(cells);
    }

    Some((alignments, rows))
}

/// Render the inline content of a table cell using the terminal formatter.
///
/// Uses `width: 0` to disable line wrapping inside cells.
///
/// The cell renders inline within a table row on `background`, or on the
/// terminal's own background when it is `None`, so it strips any leading
/// background open, trailing reset, and line fill.
fn render_cell_content(
    cell_node: Node<'_>,
    options: RenderOptions<'_>,
    background: Option<Color>,
) -> String {
    // The cell knows its background, so an inline element in it returns to
    // that background rather than to none.
    let background = background.map(|color| DefaultBackground {
        color,
        fill: BackgroundFill::Content,
    });

    let mut buf = String::new();
    {
        // Wrapping and indent are handled at the cell level, so the nested
        // renderer runs with both disabled; everything else (theme, styles,
        // HR style) is inherited.
        let cell_options = RenderOptions {
            width: 0,
            indent: 0,
            default_background: background.as_ref(),
            ..options
        };
        let mut formatter = TerminalFormatter::new(cell_node, cell_options, &mut buf);

        // `NodeValue::TableCell` is handled by the default case in
        // format_node, which visits children.
        let _ = formatter.format(cell_node);
    }

    let mut cell = buf.strip_suffix('\n').unwrap_or(&buf);
    if let Some(bg) = &background {
        let open = format!("\x1b[{}m", bg.param());
        cell = cell.strip_prefix(open.as_str()).unwrap_or(cell);
        cell = cell.strip_suffix(RESET).unwrap_or(cell);
    }

    cell.to_owned()
}

/// Pad a cell's rendered content to the target width with the given alignment.
fn pad_cell(content: &str, target_width: usize, alignment: TableAlignment) -> String {
    let vw = ansi::visual_width(content);
    let pad = target_width.saturating_sub(vw);

    match alignment {
        TableAlignment::Right => format!("{}{content}", " ".repeat(pad)),
        TableAlignment::Center => {
            let left = pad / 2;
            let right = pad - left;
            format!("{}{content}{}", " ".repeat(left), " ".repeat(right))
        }
        TableAlignment::Left | TableAlignment::None => {
            format!("{content}{}", " ".repeat(pad))
        }
    }
}

/// Byte offset in `text` just past the longest prefix whose visual width, added
/// to `base`, stays within `limit`, and the number of exact measurements taken.
///
/// `text` must be free of ANSI escapes.
/// Grapheme clusters and visual width are properties of the visible text, so an
/// escape sitting between a base character and its combining mark would hide
/// their boundary and under-count the width; pass [`ansi::visible_text`] rather
/// than a single escape-separated run.
///
/// `base` is the width already occupied ahead of `text`.
/// The cut lands on a cluster boundary, so a retained character keeps the marks
/// that modify it.
///
/// The measurement count is returned so tests can pin it: measuring is the
/// expensive step, and its count has to follow `limit` rather than the length
/// of `text`.
fn longest_fitting_prefix(text: &str, base: usize, limit: usize) -> (usize, usize) {
    // The running sum of cluster widths bounds the true width from above: the
    // interactions that render a string narrower than its parts (ZWJ emoji,
    // Arabic Lam-Alef, Tifinagh joiners) span cluster boundaries, while the ones
    // that render it wider stay inside a single cluster and so are already
    // counted by measuring the cluster whole. A prefix under the sum therefore
    // fits for certain, at O(1) per cluster.
    //
    // Past the limit the exact width decides, and it is not monotonic: a
    // Tifinagh joiner costs a column on its own and none once the consonant
    // after it completes the ligature. So an overshooting prefix is not the end
    // of the scan, it is the start of a bounded probe for one that narrows back
    // under.
    let mut end = 0;
    let mut sum = base;
    let mut probes = 0;
    let mut measurements = 0;

    for (offset, cluster) in text.grapheme_indices(true) {
        let candidate = offset + cluster.len();
        sum += cluster.width();
        if sum <= limit {
            end = candidate;
            continue;
        }

        if probes == MAX_LIGATURE_PROBES {
            break;
        }
        probes += 1;
        measurements += 1;

        let exact = base + text[..candidate].width();
        if exact > limit {
            continue;
        }

        // The exact width supersedes the estimate, so a cluster that renders
        // narrower than its parts cannot leave the sum over-counting.
        end = candidate;
        sum = exact;
        // A sequence closed and brought the prefix back under the limit; allow a
        // fresh run of probes for the next one.
        probes = 0;
    }

    (end, measurements)
}

/// Visible byte offsets at which `text` has to break so that no line exceeds
/// `limit` columns, given `base` columns already occupied on the first line.
///
/// `text` must be free of ANSI escapes, for the reason
/// [`longest_fitting_prefix`] gives.
/// A cluster wider than `limit` takes a line of its own and overflows it, since
/// splitting it would change what it renders as.
fn break_offsets(text: &str, base: usize, limit: usize) -> Vec<usize> {
    let mut cuts = Vec::new();
    let mut start = 0;
    let mut base = base;

    while start < text.len() {
        let (fit, _) = longest_fitting_prefix(&text[start..], base, limit);

        // Nothing fits beside what the line already holds, so break and try
        // again on an empty one.
        if fit == 0 && base > 0 {
            cuts.push(start);
            base = 0;
            continue;
        }

        let advance = if fit == 0 {
            text[start..].graphemes(true).next().map_or(0, str::len)
        } else {
            fit
        };
        if advance == 0 {
            break;
        }

        start += advance;
        if start >= text.len() {
            break;
        }
        cuts.push(start);
        base = 0;
    }

    cuts
}

/// Truncate a string (possibly containing ANSI escapes) to a maximum visual
/// width, marking the cut with [`TRUNCATION_MARKER`].
///
/// Content that already fits, and any content at all when `max_width` is `0`,
/// is returned unchanged.
/// The marker takes the last column, so `max_width` still bounds the result.
/// The cut falls between grapheme clusters, so a retained character keeps the
/// marks that modify it.
///
/// A retained SGR escape is followed by a reset, since its closing sequence may
/// have been truncated and [`AnsiState`] tracks only a subset of attributes.
/// A retained OSC 8 hyperlink is closed before the truncation marker if its
/// terminator was truncated, so the marker, cell padding, and border are not
/// linked.
/// Other escapes are dropped because nothing here can close an unterminated
/// sequence.
fn truncate_to_visual_width(content: &str, max_width: usize) -> String {
    let visible = ansi::visible_text(content);
    if max_width == 0 || visible.width() <= max_width {
        return content.to_string();
    }

    // The marker takes the last column.
    let (visible_end, _) = longest_fitting_prefix(&visible, 0, max_width - 1);

    let mut out = String::new();
    let mut kept = KeptEscapes::default();
    let mut visible_pos = 0;

    for segment in ansi::segments(content) {
        match segment {
            Segment::Escape(escape) => kept.keep(escape, &mut out),
            Segment::Text(text) => {
                // Visible offsets advance one-for-one with the bytes of a run,
                // so the cut needs no lookup back into the source.
                let take = min(text.len(), visible_end - visible_pos);
                out.push_str(&text[..take]);
                visible_pos += take;
                if visible_pos == visible_end {
                    break;
                }
            }
        }
    }

    // An escape never ends in a space, so this only trims visible padding.
    while out.ends_with(' ') {
        out.pop();
    }

    // Close any open hyperlink before the truncation marker.
    if kept.link.is_some() {
        out.push_str(HYPERLINK_END);
    }
    out.push(TRUNCATION_MARKER);
    // `AnsiState` tracks only some attributes, so whether a reset is owed cannot
    // depend on what it understood: an untracked one (inverse video, dim) would
    // otherwise leak past the cell with its closer discarded.
    if kept.sgr {
        out.push_str(RESET);
    }

    out
}

/// Escape sequences retained in a truncated cell and the state they leave open.
#[derive(Default)]
struct KeptEscapes {
    /// Whether any SGR escape was retained.
    sgr: bool,

    /// Start sequence of the open OSC 8 hyperlink, if any.
    link: Option<String>,
}

impl KeptEscapes {
    /// Append `escape` to `out` if a truncated cell can safely retain it.
    ///
    /// SGR and OSC 8 escapes are retained because the cell can close both after
    /// truncation.
    /// Other escapes are dropped so they cannot leak past the cell.
    fn keep(&mut self, escape: &str, out: &mut String) {
        if ansi::is_sgr(escape) {
            self.sgr = true;
        } else if escape.starts_with(HYPERLINK_PREFIX) {
            self.link = osc::hyperlink_after(escape, self.link.take());
        } else {
            return;
        }

        out.push_str(escape);
    }
}

/// Word-wrap a string (possibly containing ANSI escapes) to a maximum visual
/// width.
///
/// Returns a `Vec` of lines, each fitting within `max_width` visible
/// characters.
/// Words are split at space boundaries; a single word longer than `max_width`
/// is hard-broken at the character level.
///
/// ANSI escape state (including OSC 8 hyperlinks) is closed at each line break
/// and reopened on the continuation line.
fn wrap_to_visual_width(content: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 || ansi::visual_width(content) <= max_width {
        return vec![content.to_string()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    // State committed to `current` — updated only when a word is flushed.
    let mut state = CarriedState::default();

    // Accumulate the current word (visible chars + interspersed ANSI).
    let mut word = String::new();

    for segment in ansi::segments(content) {
        let text = match segment {
            // Append the escape to the word buffer (not yet committed).
            Segment::Escape(escape) => {
                word.push_str(escape);
                continue;
            }
            Segment::Text(text) => text,
        };

        for c in text.chars() {
            if c != ' ' {
                word.push(c);
                continue;
            }

            // Flush the pending word.
            flush_word(&mut lines, &mut current, &mut state, &word, max_width);
            word.clear();

            // Preserve a leading space before the first visible character (such
            // as inline code padding); drop spaces at the start of wrapped
            // lines.
            let vw = ansi::visual_width(&current);
            let opens_content = vw == 0 && lines.is_empty();
            if (vw > 0 || opens_content) && vw < max_width {
                current.push(' ');
            } else if vw >= max_width {
                // Line is full — break before the space.
                finalize_line(&mut lines, &mut current, &state);
                current = state.restore_sequence();
            }
        }
    }

    // Flush any remaining word.
    if !word.is_empty() {
        flush_word(&mut lines, &mut current, &mut state, &word, max_width);
    }

    // Drop a trailing line that contains only ANSI escape sequences (for
    // example, closing escapes after a trailing code pad broke the line).
    // `finalize_line` already emitted the matching close sequences at the
    // break.
    if ansi::visual_width(&current) > 0 || (lines.is_empty() && !current.is_empty()) {
        lines.push(current);
    }

    // Ensure we return at least one (possibly empty) line.
    if lines.is_empty() {
        lines.push(String::new());
    }

    lines
}

/// Flush a completed word onto the current line, breaking if needed.
///
/// Uses `visual_width` on accumulated strings rather than per-character
/// tracking, so multi-codepoint sequences (VS16 emoji, ZWJ) are measured
/// correctly.
fn flush_word(
    lines: &mut Vec<String>,
    current: &mut String,
    state: &mut CarriedState,
    word: &str,
    max_width: usize,
) {
    let word_vw = ansi::visual_width(word);

    if word_vw == 0 {
        // Word contains only ANSI escapes — append without consuming width.
        current.push_str(word);
        state.update_from_str(word);
        return;
    }

    let current_vw = ansi::visual_width(current);

    // Case 1: word fits on the current line.
    if current_vw + word_vw <= max_width {
        current.push_str(word);
        state.update_from_str(word);
        return;
    }

    // Case 2: doesn't fit, but the word fits on a fresh line.
    if word_vw <= max_width {
        // Trim any trailing space; skip finalizing if no visible text remains
        // (for example, when the line only held a leading space).
        if current.ends_with(' ') {
            current.pop();
        }
        if ansi::visual_width(current) > 0 {
            finalize_line(lines, current, state);
            *current = state.restore_sequence();
        }
        current.push_str(word);
        state.update_from_str(word);
        return;
    }

    // Case 3: single word exceeds max_width — hard-break it.
    if current.ends_with(' ') {
        current.pop();
    }
    if ansi::visual_width(current) > 0 {
        finalize_line(lines, current, state);
        *current = state.restore_sequence();
    }
    hard_break_into(lines, current, state, word, max_width);
}

/// Close active escapes in `state`, push `current` to `lines`, and reset
/// `current` for the next line.
fn finalize_line(lines: &mut Vec<String>, current: &mut String, state: &CarriedState) {
    current.push_str(&state.close_sequence());
    lines.push(std::mem::take(current));
}

/// Escape state carried across wrapped lines of a table cell.
#[derive(Default)]
struct CarriedState {
    /// Active SGR attributes.
    attrs: AnsiState,

    /// Start sequence of the active OSC 8 hyperlink, if any.
    link: Option<String>,
}

impl CarriedState {
    /// Track the effect of a single escape.
    fn update(&mut self, escape: &str) {
        let _affects_background = self.attrs.update(escape);
        self.link = osc::hyperlink_after(escape, self.link.take());
    }

    /// Track the effect of every escape in `s`.
    fn update_from_str(&mut self, s: &str) {
        for segment in ansi::segments(s) {
            if let Segment::Escape(escape) = segment {
                self.update(escape);
            }
        }
    }

    /// Escapes that close the active hyperlink and reset SGR attributes at a
    /// line break, preventing either from leaking into cell padding or borders.
    fn close_sequence(&self) -> String {
        let mut close = String::new();
        if self.link.is_some() {
            close.push_str(HYPERLINK_END);
        }
        if self.attrs.is_active() {
            close.push_str(RESET);
        }
        close
    }

    /// Escapes that reopen the active SGR attributes and hyperlink on the next
    /// line.
    fn restore_sequence(&self) -> String {
        let mut restore = self.attrs.restore_sequence();
        if let Some(link) = &self.link {
            restore.push_str(link);
        }
        restore
    }
}

/// Hard-break a word that exceeds `max_width` across multiple lines, preserving
/// ANSI escape state.
///
/// Breaks fall between grapheme clusters, so a cluster wider than the remaining
/// room moves to the next line whole rather than leaving its combining marks
/// behind.
/// Every escape is kept: nothing is discarded when wrapping, so a pair whose
/// halves land on different lines stays balanced.
fn hard_break_into(
    lines: &mut Vec<String>,
    current: &mut String,
    state: &mut CarriedState,
    word: &str,
    max_width: usize,
) {
    // Break points are decided over the visible text, where cluster boundaries
    // are visible, then applied to the source below.
    let visible = ansi::visible_text(word);
    let mut cuts = break_offsets(&visible, ansi::visual_width(current), max_width)
        .into_iter()
        .peekable();
    let mut visible_pos = 0;

    for segment in ansi::segments(word) {
        let text = match segment {
            Segment::Escape(escape) => {
                state.update(escape);
                current.push_str(escape);
                continue;
            }
            Segment::Text(text) => text,
        };

        let mut rest = text;
        while let Some(&cut) = cuts.peek() {
            if cut > visible_pos + rest.len() {
                break;
            }

            let take = cut - visible_pos;
            current.push_str(&rest[..take]);
            visible_pos += take;
            rest = &rest[take..];
            cuts.next();

            finalize_line(lines, current, state);
            *current = state.restore_sequence();
        }

        current.push_str(rest);
        visible_pos += rest.len();
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
