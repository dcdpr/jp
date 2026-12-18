use std::ops::Range;

use comfy_table::{Cell, CellAlignment, Row, Table};

use crate::width::display_width;

pub const EMPTY: &str = "                   ";
pub const UTF8_FULL: &str = "││──├──┤     ──╭╮╰╯";

/// Extra columns added by the [`EMPTY`] preset before the value column, beyond
/// the label column's width: one space before the label, one after the label,
/// and one before the value.
const VALUE_COLUMN_OFFSET: usize = 3;

/// Number of spaces between adjacent columns in a multi-column list.
const LIST_COLUMN_GAP: usize = 4;

/// A value rendered in a key-value details view.
#[derive(Debug, Clone)]
pub enum DetailValue {
    /// A single value.
    Scalar(String),

    /// A list of items: a multi-line cell in the pretty view, one row per item
    /// in markdown, and a JSON array in the JSON views.
    List(DetailList),
}

/// The items of a [`DetailValue::List`] and their pretty-view layout.
///
/// Layout only affects the pretty view: markdown always renders one row per
/// item, and JSON renders an array of each item's [`DetailItem::json`].
#[derive(Debug, Clone)]
pub struct DetailList {
    pub items: Vec<DetailItem>,

    /// Prefix each item with its 1-based index.
    ///
    /// Use this when items are addressed by number elsewhere (for example, by a
    /// CLI flag).
    pub numbered: bool,

    pub flow: ListFlow,
}

impl DetailList {
    /// Create an unnumbered list with one item per line.
    #[must_use]
    pub const fn new(items: Vec<DetailItem>) -> Self {
        Self {
            items,
            numbered: false,
            flow: ListFlow::Single,
        }
    }

    /// Prefix each item with its 1-based index.
    #[must_use]
    pub const fn numbered(mut self) -> Self {
        self.numbered = true;
        self
    }

    /// Lay out items in columns, on lines of at most `max_width` columns.
    #[must_use]
    pub const fn in_columns(mut self, max_width: usize) -> Self {
        self.flow = ListFlow::Columns { max_width };
        self
    }
}

impl From<Vec<DetailItem>> for DetailList {
    fn from(items: Vec<DetailItem>) -> Self {
        Self::new(items)
    }
}

/// How the pretty view lays out a list's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListFlow {
    /// One item per line.
    #[default]
    Single,

    /// Fill columns top to bottom, then left to right.
    ///
    /// Tries increasing line counts starting from 1, using the fewest columns
    /// needed to hold all items in that many lines, and picks the first layout
    /// that fits the available width.
    /// Layouts with more columns at the same line count are not tried, so the
    /// result can take more lines than the fewest that could fit.
    ///
    /// Uses the terminal width capped at `max_width`, or `max_width` when the
    /// terminal width is unknown.
    /// Columns differ in item count by at most one, with shorter columns last.
    /// Falls back to one item per line if any item contains a newline.
    Columns { max_width: usize },
}

/// An item in a [`DetailValue::List`].
///
/// Carries a human-facing `text` form (pretty + markdown) and a structured
/// `json` form (JSON views) so the two can differ: a list can read as `cmd
/// (Current Date): cmd://...` in the terminal while serializing as an object in
/// JSON.
#[derive(Debug, Clone)]
pub struct DetailItem {
    pub text: String,
    pub json: serde_json::Value,
}

impl DetailItem {
    /// An item with distinct text and JSON forms.
    #[must_use]
    pub fn new(text: impl Into<String>, json: serde_json::Value) -> Self {
        Self {
            text: text.into(),
            json,
        }
    }

    /// An item whose text and JSON forms are the same plain string.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            json: serde_json::Value::String(text.clone()),
            text,
        }
    }
}

/// A labeled row in a key-value details view.
#[derive(Debug, Clone)]
pub struct DetailRow {
    pub label: String,
    pub value: DetailValue,
}

impl DetailRow {
    /// A labeled single-value row.
    #[must_use]
    pub fn scalar(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: DetailValue::Scalar(value.into()),
        }
    }

    /// A labeled multi-value row.
    #[must_use]
    pub fn list(label: impl Into<String>, values: impl Into<DetailList>) -> Self {
        Self {
            label: label.into(),
            value: DetailValue::List(values.into()),
        }
    }
}

/// The body of a details view: either a record or a listing.
///
/// The variant fixes the JSON shape, so a command's output shape is a property
/// of the command rather than of the data a given invocation happens to hold.
/// A [`Fields`] view is always a JSON object and an [`Items`] view is always a
/// JSON array, including when either is empty — a consumer never needs a
/// fallback for a shape that changed under it.
///
/// The two are separate variants rather than one row type with an optional
/// label so that a record cannot acquire an unlabeled row, or a listing a
/// labeled one, which is what would make the shape data-dependent.
///
/// [`Fields`]: Details::Fields
/// [`Items`]: Details::Items
#[derive(Debug, Clone)]
pub enum Details {
    /// Named fields, keyed by label.
    /// Renders as a JSON object.
    Fields(Vec<DetailRow>),

    /// An unnamed sequence.
    /// Renders as a JSON array of each item's [`DetailItem::json`], so a
    /// structured item survives the trip rather than collapsing to its display
    /// text.
    Items(Vec<DetailItem>),
}

impl Details {
    /// Whether the view carries nothing to render.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Fields(rows) => rows.is_empty(),
            Self::Items(items) => items.is_empty(),
        }
    }
}

/// Render a list table with unicode box-drawing characters.
///
/// When `footer` is true, the header row is repeated at the bottom of the table
/// so it stays visible when the top has scrolled off screen.
#[must_use]
pub fn list(header: Row, rows: Vec<Row>, footer: bool) -> String {
    let mut table = Table::new();
    table.load_preset(UTF8_FULL);
    table.set_header(header);
    table.add_rows(rows);

    let rendered = table.trim_fmt();

    if !footer {
        return rendered;
    }

    // Splice a copy of the header row before the bottom border.
    // Rendered structure:
    //   [0] top border       ╭──╮
    //   [1] header content   │..│
    //   [2] separator        ├──┤
    //   [3..n-1] data rows   │..│
    //   [n] bottom border    ╰──╯
    let lines: Vec<&str> = rendered.lines().collect();
    if lines.len() < 6 {
        return rendered;
    }

    let header_content = lines[1];
    let separator = lines[2];

    let mut out =
        String::with_capacity(rendered.len() + separator.len() + header_content.len() + 2);
    for line in &lines[..lines.len() - 1] {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(separator);
    out.push('\n');
    out.push_str(header_content);
    out.push('\n');

    if let Some(last) = lines.last() {
        out.push_str(last);
    }

    out
}

/// Render a list table as a pipe-delimited markdown table.
///
/// Produces output like:
///
/// ```text
/// | ID   | #  | Activity |
/// |------|---:|----------|
/// | abc  |  3 | 2m ago   |
/// ```
#[must_use]
#[expect(clippy::needless_pass_by_value)]
pub fn list_markdown(header: Row, rows: Vec<Row>) -> String {
    let all_rows: Vec<&Row> = std::iter::once(&header).chain(rows.iter()).collect();
    let col_count = max_columns(&all_rows);
    let widths = column_widths(&all_rows, col_count);

    let mut out = String::new();

    // Header row
    push_md_row(&mut out, &header, &widths, col_count);

    // Separator row
    out.push('|');
    for w in &widths {
        out.push_str(&format!(" {} |", "-".repeat(*w)));
    }
    out.push('\n');

    // Data rows
    for row in &rows {
        push_md_row(&mut out, row, &widths, col_count);
    }

    out
}

/// Render a list table as a JSON array of objects.
///
/// Each row becomes an object keyed by the header cell content.
#[must_use]
#[expect(clippy::needless_pass_by_value)]
pub fn list_json(header: Row, rows: Vec<Row>) -> serde_json::Value {
    let headers: Vec<String> = header
        .cell_iter()
        .map(|c| strip_ansi_escapes::strip_str(c.content()))
        .collect();

    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::new();
            for (idx, cell) in row.cell_iter().enumerate() {
                let key = headers.get(idx).cloned().unwrap_or_else(|| idx.to_string());
                let val = strip_ansi_escapes::strip_str(cell.content());
                obj.insert(key, val.into());
            }
            serde_json::Value::Object(obj)
        })
        .collect();

    serde_json::Value::Array(items)
}

/// Render a details view as a borderless table.
///
/// `width` is the terminal width in columns, or `None` when unknown.
/// Only lists using [`ListFlow::Columns`] use `width`.
#[must_use]
pub fn details(title: Option<&str>, body: Details, width: Option<usize>) -> String {
    let mut buf = String::new();

    if let Some(title) = title {
        buf.push_str(title);
        if !body.is_empty() {
            buf.push_str("\n\n");
        }
    }

    let mut table = Table::new();
    table.load_preset(EMPTY);
    match body {
        Details::Fields(rows) => {
            let label_width = rows
                .iter()
                .map(|row| display_width(&row.label))
                .max()
                .unwrap_or(0);
            let value_offset = label_width + VALUE_COLUMN_OFFSET;

            for row in rows {
                table.add_row(detail_pretty_row(row, value_offset, width));
            }
        }
        // A listing has no key column, so each item is a single cell.
        Details::Items(items) => {
            for item in items {
                let mut row = Row::new();
                row.add_cell(Cell::new(item.text).set_alignment(CellAlignment::Left));
                table.add_row(row);
            }
        }
    }
    buf.push_str(&table.trim_fmt());

    buf
}

/// Build a pretty (borderless table) row from a detail row.
///
/// A list value renders with the label on its own line and the items beneath it
/// (the leading newline pushes the items below the label, indented into the
/// value column, which starts `value_offset` columns into the line).
fn detail_pretty_row(row: DetailRow, value_offset: usize, width: Option<usize>) -> Row {
    let value = match row.value {
        DetailValue::Scalar(s) => s,
        DetailValue::List(list) => format!("\n{}", pretty_list(list, value_offset, width)),
    };

    let mut r = Row::new();
    r.add_cell(Cell::new(row.label).set_alignment(CellAlignment::Right));
    r.add_cell(Cell::new(value).set_alignment(CellAlignment::Left));
    r
}

/// Render a list for a value column starting at `offset` columns, with an
/// optional terminal `width`.
///
/// Numbers are right-aligned so item text stays in one column past the tenth
/// item.
fn pretty_list(list: DetailList, offset: usize, width: Option<usize>) -> String {
    let number_width = list.items.len().to_string().len();
    let cells: Vec<String> = list
        .items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            if list.numbered {
                format!("{:>number_width$}. {}", index + 1, item.text)
            } else {
                item.text
            }
        })
        .collect();

    match list.flow {
        ListFlow::Single => cells.join("\n"),
        ListFlow::Columns { max_width } => {
            let line_width = width.map_or(max_width, |width| width.min(max_width));
            in_columns(&cells, line_width.saturating_sub(offset))
        }
    }
}

/// Lay out `cells` in columns filled top to bottom, choosing the layout as
/// [`ListFlow::Columns`] describes.
///
/// Falls back to one cell per line when two columns do not fit, or when any
/// cell contains a newline.
fn in_columns(cells: &[String], width: usize) -> String {
    // Multi-line cells have no single column width to align against.
    if cells.iter().any(|cell| cell.contains('\n')) {
        return cells.join("\n");
    }

    let widths: Vec<usize> = cells.iter().map(|cell| display_width(cell)).collect();

    for rows in 1..cells.len() {
        let columns = split_evenly(cells.len(), cells.len().div_ceil(rows));
        let column_widths: Vec<usize> = columns
            .iter()
            .map(|column| widths[column.clone()].iter().copied().max().unwrap_or(0))
            .collect();
        let total =
            column_widths.iter().sum::<usize>() + LIST_COLUMN_GAP * (column_widths.len() - 1);

        if total <= width {
            return render_columns(cells, &widths, &columns, &column_widths);
        }
    }

    cells.join("\n")
}

/// Partition `count` items into `columns` consecutive ranges that differ in
/// item count by at most one, with the larger ranges first.
fn split_evenly(count: usize, columns: usize) -> Vec<Range<usize>> {
    let base = count / columns;
    let extra = count % columns;

    let mut start = 0;
    (0..columns)
        .map(|column| {
            let end = start + base + usize::from(column < extra);
            let range = start..end;
            start = end;
            range
        })
        .collect()
}

/// Render `cells` row by row across `columns`, padding each cell to its column
/// width plus [`LIST_COLUMN_GAP`] when another cell follows on the same row.
///
/// `widths` holds each cell's display width, and `column_widths` holds each
/// column's maximum display width.
fn render_columns(
    cells: &[String],
    widths: &[usize],
    columns: &[Range<usize>],
    column_widths: &[usize],
) -> String {
    let rows = columns.first().map_or(0, Range::len);
    let mut lines = Vec::with_capacity(rows);

    for row in 0..rows {
        let mut line = String::new();
        for (index, column) in columns.iter().enumerate() {
            if row >= column.len() {
                break;
            }

            let cell = column.start + row;
            line.push_str(&cells[cell]);

            let followed = columns.get(index + 1).is_some_and(|next| row < next.len());
            if followed {
                let padding = column_widths[index] - widths[cell] + LIST_COLUMN_GAP;
                line.push_str(&" ".repeat(padding));
            }
        }
        lines.push(line);
    }

    lines.join("\n")
}

/// Render a key-value details table as a pipe-delimited markdown table.
#[must_use]
pub fn details_markdown(title: Option<&str>, body: Details) -> String {
    let mut buf = String::new();

    if let Some(title) = title {
        buf.push_str(title);
        if !body.is_empty() {
            buf.push('\n');
        }
    }

    if body.is_empty() {
        return buf;
    }

    let md_rows = detail_markdown_rows(body);
    let row_refs: Vec<&Row> = md_rows.iter().collect();
    let col_count = max_columns(&row_refs);
    let widths = column_widths(&row_refs, col_count);

    for row in &md_rows {
        push_md_row(&mut buf, row, &widths, col_count);
    }

    buf
}

/// Flatten detail rows into pipe-table rows.
///
/// A list value expands to one row per item: the label sits on the first item's
/// row and continuation rows carry a blank label cell so the table stays
/// aligned.
fn detail_markdown_rows(body: Details) -> Vec<Row> {
    let mut out = Vec::new();
    match body {
        Details::Fields(rows) => {
            for row in rows {
                match row.value {
                    DetailValue::Scalar(s) => out.push(md_row(Some(&row.label), &s)),
                    DetailValue::List(list) => {
                        for (idx, item) in list.items.iter().enumerate() {
                            let label = if idx == 0 { row.label.as_str() } else { "" };
                            out.push(md_row(Some(label), &item.text));
                        }
                    }
                }
            }
        }
        // A listing has no key column.
        Details::Items(items) => {
            for item in items {
                out.push(md_row(None, &item.text));
            }
        }
    }
    out
}

fn md_row(label: Option<&str>, value: &str) -> Row {
    let mut r = Row::new();
    if let Some(label) = label {
        r.add_cell(Cell::new(label));
    }
    r.add_cell(Cell::new(value));
    r
}

/// Render a details view as JSON.
///
/// The [`Details`] variant fixes the shape of `details`, so it is the same for
/// every invocation of a given command: [`Details::Fields`] is an object keyed
/// by label, [`Details::Items`] is an array.
/// An empty view keeps its variant's shape, so a consumer never meets `{}`
/// where it expected `[]`.
///
/// A field's value keeps its own form: a scalar is a string, a list is an array
/// of each item's [`DetailItem::json`], so structure survives the trip rather
/// than collapsing to display text.
#[must_use]
pub fn details_json(title: Option<&str>, body: Details) -> serde_json::Value {
    let details = match body {
        Details::Fields(rows) => {
            let mut map = serde_json::Map::new();
            for DetailRow { label, value } in rows {
                map.insert(strip(&label), detail_json_value(value));
            }
            serde_json::Value::Object(map)
        }
        Details::Items(items) => {
            serde_json::Value::Array(items.into_iter().map(|item| item.json).collect())
        }
    };

    serde_json::json!({
        "title": title,
        "details": details,
    })
}

fn detail_json_value(value: DetailValue) -> serde_json::Value {
    match value {
        DetailValue::Scalar(s) => strip(&s).into(),
        DetailValue::List(list) => list
            .items
            .into_iter()
            .map(|item| item.json)
            .collect::<Vec<_>>()
            .into(),
    }
}

fn strip(s: &str) -> String {
    strip_ansi_escapes::strip_str(s)
}

/// Find the maximum column count across all rows.
fn max_columns(rows: &[&Row]) -> usize {
    rows.iter()
        .map(|r| r.cell_iter().count())
        .max()
        .unwrap_or(0)
}

/// Compute the visual width needed for each column.
fn column_widths(rows: &[&Row], col_count: usize) -> Vec<usize> {
    let mut widths = vec![0_usize; col_count];
    for row in rows {
        for (idx, cell) in row.cell_iter().enumerate() {
            if idx < col_count {
                let content = strip_ansi_escapes::strip_str(cell.content());
                widths[idx] = widths[idx].max(content.len());
            }
        }
    }
    // Minimum width of 1 so separators look reasonable.
    for w in &mut widths {
        *w = (*w).max(1);
    }
    widths
}

/// Write a single pipe-delimited row.
fn push_md_row(out: &mut String, row: &Row, widths: &[usize], col_count: usize) {
    out.push('|');
    for idx in 0..col_count {
        let content = row
            .cell_iter()
            .nth(idx)
            .map_or_default(|c| strip_ansi_escapes::strip_str(c.content()));

        let w = widths.get(idx).copied().unwrap_or(1);
        out.push_str(&format!(" {content:<w$} |"));
    }
    out.push('\n');
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
