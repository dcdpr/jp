//! Where in a rendered file an element sits that is about a range of the file,
//! as the composer is while it writes about one: in the flow of the text, right
//! under the text the range ends in.
//!
//! Under a paragraph, a heading, a table, or a code block, that is after the
//! block.
//! In a list it is inside the list item the range ends in, under the item's own
//! text and over the lists nested in it: a list is one block however many items
//! it holds, and the end of a long one is far from most of its items.
//! [`under_part`] seats an element inside a code block or a table, directly
//! beneath the line or the row where the range ends, by splitting the `<pre>`
//! or the `<table>` into two elements ([`Seat::Line`], [`Seat::Row`]).
//! [`mend`] rejoins the split parts once no seated element remains between
//! them.
//!
//! The two parts of a split table are tables of their own, whose columns the
//! browser sizes by what each part holds.
//! Splitting sets the widths the whole table's columns had as the minimum
//! widths of each part's columns, so the columns of the two parts line up, and
//! [`mend`] removes them once the table is whole.
//!
//! The element is moved to its seat rather than drawn there, since the file's
//! text is HTML the server rendered, which each block holds as it came.
//! Elements can share a seat, each saying where among the others it sits
//! ([`Order`]).

use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, Node};

use crate::highlight::{self, BLOCK, PLAIN};

/// Class applied to the lower part of a split code block or table, and to the
/// table section in it that continues a section of the upper part.
pub const SPLIT: &str = "jp-split";

/// Class applied to the upper part of a split code block or table.
pub const SPLIT_TOP: &str = "jp-split-top";

/// Class applied to a table section of a lower part ([`SPLIT`]) when an odd
/// number of the section's rows stayed in the parts above it.
///
/// The stylesheet stripes every second row of a section, so the rows of such a
/// section are striped the other way round to keep the stripes they had.
pub const SPLIT_ODD: &str = "jp-split-odd";

/// Marker class on a seated element that keeps an enclosing split code block or
/// table open.
const SPLITS: &str = "jp-splits";

/// The CSS property that keeps a column of a split table's part as wide as the
/// whole table's column was.
const MIN_WIDTH: &str = "min-width";

/// The selector of a table row.
const ROW: &str = "tr";

/// The selector of a list item.
const ITEM: &str = "li";

/// The selector of a list nested right in the element it is asked of.
const NESTED: &str = ":scope > ul, :scope > ol";

/// The selector of the code element of a code block.
const CODE: &str = "pre > code";

/// A place in the text of a rendered file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seat {
    /// Inside the list item `item`, before the list `nested` in it, or at its
    /// end when it holds none.
    Item {
        item: Element,
        nested: Option<Element>,
    },

    /// Right after a block of the file, or after the first part of a code block
    /// or a table split there.
    Block(Element),

    /// Inside the code block `pre`, right after the line ending `ending`, with
    /// more lines of the code block after it.
    ///
    /// Taking the seat splits the code block there.
    Line { pre: Element, ending: Node },

    /// Inside the table `table`, right after its row `row`, with more rows of
    /// the table after it.
    ///
    /// Taking the seat splits the table there.
    Row { table: Element, row: Element },
}

/// Where an element sits among those that share its seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Right under the text, before the others.
    First,

    /// After the others.
    Last,
}

/// The seat under the text the bytes `bytes` of `source` end in, in the file
/// drawn in `pane`; `None` when none of their text is drawn.
#[must_use]
pub fn under(pane: &Element, source: &str, bytes: [usize; 2]) -> Option<Seat> {
    seat_of(pane, &last_element(pane, source, bytes)?)
}

/// Find the seat beneath the line of a code block or the row of a table where
/// `bytes` ends in `pane`, when more lines or rows follow (or the block is
/// already split there); otherwise fall back to [`under`].
#[must_use]
pub fn under_part(pane: &Element, source: &str, bytes: [usize; 2]) -> Option<Seat> {
    let element = last_element(pane, source, bytes)?;

    within(&element).or_else(|| seat_of(pane, &element))
}

/// Return the [`Seat`] inside the code block or the table that holds `element`,
/// beneath the line or the row `element` is in.
///
/// Returns `None` when `element` is in neither, or is in the last line or row
/// of a block that is not split after it.
fn within(element: &Element) -> Option<Seat> {
    if let Some((pre, ending)) = line_ending(element) {
        if ending.next_sibling().is_some() {
            return Some(Seat::Line { pre, ending });
        }

        return pre
            .class_list()
            .contains(SPLIT_TOP)
            .then_some(Seat::Block(pre));
    }

    let (table, row) = row_of(element)?;
    if rows_follow(&row) {
        return Some(Seat::Row { table, row });
    }

    table
        .class_list()
        .contains(SPLIT_TOP)
        .then_some(Seat::Block(table))
}

/// Return the DOM element containing the end of `bytes` in `source` within
/// `pane`.
fn last_element(pane: &Element, source: &str, bytes: [usize; 2]) -> Option<Element> {
    let spans = highlight::spans(pane);
    let last = highlight::ranges(&spans, source, bytes).pop()?;

    highlight::element_of(&last.end_container().ok()?)
}

/// Return the [`Seat`] beneath `element` within `pane`.
fn seat_of(pane: &Element, element: &Element) -> Option<Seat> {
    let item = element
        .closest(ITEM)
        .ok()
        .flatten()
        .filter(|item| pane.contains(Some(item)));
    if let Some(item) = item {
        let nested = item.query_selector(NESTED).ok().flatten();
        return Some(Seat::Item { item, nested });
    }

    element.closest(BLOCK).ok().flatten().map(Seat::Block)
}

/// The byte of the source at which the text `seat` is under ends: that of the
/// block, of the list item's own text, without the lists nested in it, of the
/// line of a code block, or of the row of a table.
///
/// `None` when the seat is under no text of the file.
#[must_use]
pub fn end(seat: &Seat) -> Option<usize> {
    let (within, nested) = match seat {
        Seat::Item { item, nested } => (item, nested.as_ref()),
        Seat::Block(block) => (block, None),
        Seat::Line { pre, ending } => {
            return highlight::spans(pre)
                .into_iter()
                .filter(|(element, _)| before(element, ending))
                .map(|(_, span)| span.end)
                .max();
        }
        Seat::Row { row, .. } => (row, None),
    };

    highlight::spans(within)
        .into_iter()
        .filter(|(element, _)| !nested.is_some_and(|nested| nested.contains(Some(element))))
        .map(|(_, span)| span.end)
        .max()
}

/// Whether `node` comes before `other` in the document.
fn before(node: &Node, other: &Node) -> bool {
    node.compare_document_position(other) & Node::DOCUMENT_POSITION_FOLLOWING != 0
}

/// Return the enclosing `<pre>` element and the text node containing the
/// newline after `element`, or `None` if `element` is not inside a code block
/// or has no trailing newline.
fn line_ending(element: &Element) -> Option<(Element, Node)> {
    let code = element.closest(CODE).ok().flatten()?;
    let pre = code.parent_element()?;
    // The line, or its token, that sits right in the code.
    let code: &Node = &code;
    let mut node: Node = element.clone().into();
    while node.parent_node().as_ref() != Some(code) {
        node = node.parent_node()?;
    }

    let mut next = node.next_sibling();
    while let Some(sibling) = next {
        let ends = sibling.node_type() == Node::TEXT_NODE
            && sibling
                .text_content()
                .is_some_and(|text| text.contains('\n'));
        if ends {
            return Some((pre, sibling));
        }
        next = sibling.next_sibling();
    }

    None
}

/// Return the table that holds `element` and the row of it `element` is in.
///
/// Returns `None` when `element` is in no table row, or the row is not in a
/// section (`<thead>`, `<tbody>`) of its table, as the rows of a table parsed
/// from HTML are.
fn row_of(element: &Element) -> Option<(Element, Element)> {
    let row = element.closest(ROW).ok().flatten()?;
    let table = row.parent_element()?.parent_element().filter(is_table)?;

    Some((table, row))
}

/// Return whether the table of `row` holds a row after `row`: in the section of
/// `row`, or in a section after it.
fn rows_follow(row: &Element) -> bool {
    if row.next_element_sibling().is_some() {
        return true;
    }

    let mut next = row
        .parent_element()
        .and_then(|section| section.next_element_sibling());
    while let Some(section) = next {
        if section.first_element_child().is_some() {
            return true;
        }
        next = section.next_element_sibling();
    }

    false
}

fn is_table(element: &Element) -> bool {
    element.tag_name() == "TABLE"
}

/// Move `host` to `seat`, `order` among the elements seated there, unless it
/// sits there already.
///
/// Moving an element takes the keyboard from a field in it, so one that sits
/// where it should is left alone.
///
/// Returns whether a code block or a table was split for it, which moves lines
/// or rows to another element.
pub fn take(host: &Element, seat: &Seat, order: Order) -> bool {
    let split = match seat {
        Seat::Line { pre, ending } => split_code(pre, ending).is_some(),
        Seat::Row { table, row } => split_table(table, row).is_some(),
        Seat::Item { .. } | Seat::Block(_) => false,
    };
    if split {
        drop(host.class_list().add_1(SPLITS));
    }

    let host: &Node = host;
    let is_seated = |node: &Node| node == host || plain(node);
    let (parent, end): (Option<Node>, Option<Node>) = match seat {
        Seat::Item { item, nested } => (Some(item.clone().into()), nested.clone().map(Into::into)),
        // Right after the first part of the code block or the table, once
        // split.
        Seat::Block(block) | Seat::Line { pre: block, .. } | Seat::Row { table: block, .. } => {
            let mut next = block.next_sibling();
            while let Some(node) = next.as_ref().filter(|node| is_seated(node)) {
                next = node.next_sibling();
            }
            (block.parent_node(), next)
        }
    };
    let Some(parent) = parent else {
        return split;
    };

    // The elements seated before `end`, last to first.
    let mut seated = vec![];
    let mut previous = match &end {
        Some(end) => end.previous_sibling(),
        None => parent.last_child(),
    };
    while let Some(node) = previous.filter(|node| is_seated(node)) {
        previous = node.previous_sibling();
        seated.push(node);
    }
    let (there, before) = match order {
        Order::First => (seated.last(), seated.last().or(end.as_ref())),
        Order::Last => (seated.first(), end.as_ref()),
    };
    if there != Some(host) {
        // A seat that can't take the host leaves it where it was, still usable.
        drop(parent.insert_before(host, before));
    }

    split
}

/// Whether `node` is an element seated in the file's text, and no part of it.
fn plain(node: &Node) -> bool {
    node.dyn_ref::<Element>()
        .is_some_and(|element| element.class_list().contains(PLAIN))
}

/// Split `pre` after `ending`, moving subsequent lines into a cloned `<pre>`
/// element inserted immediately after `pre`.
///
/// Returns `None` without mutating the DOM if no sibling follows `ending`.
fn split_code(pre: &Element, ending: &Node) -> Option<()> {
    ending.next_sibling()?;
    let code = ending.parent_node()?;
    let parent = pre.parent_node()?;

    let below = pre.clone_node().ok()?.dyn_into::<Element>().ok()?;
    let below_code = code.clone_node().ok()?;
    below.append_child(&below_code).ok()?;
    while let Some(line) = ending.next_sibling() {
        below_code.append_child(&line).ok()?;
    }

    // A copy of a code block split before is a split part as well.
    below.class_list().remove_1(SPLIT_TOP).ok()?;
    below.class_list().add_1(SPLIT).ok()?;
    parent
        .insert_before(&below, pre.next_sibling().as_ref())
        .ok()?;
    drop(pre.class_list().add_1(SPLIT_TOP));

    Some(())
}

/// Split `table` after `row`, moving the rows after `row` into a copy of
/// `table` inserted immediately after `table`.
///
/// The rows that follow `row` in its section move into a copy of that section
/// ([`SPLIT`]), and the sections after it move as they are.
/// The copied section carries [`SPLIT_ODD`] when an odd number of the section's
/// rows stay above it.
/// The columns of both parts keep the widths the columns of `table` had
/// ([`pin`]).
///
/// Returns `None` without mutating the DOM if no row follows `row`.
fn split_table(table: &Element, row: &Element) -> Option<()> {
    if !rows_follow(row) {
        return None;
    }
    let section = row.parent_element()?;
    let parent = table.parent_node()?;
    // Read before any row moves: the columns are those of the whole table.
    let widths = column_widths(row);

    let below = table.clone_node().ok()?.dyn_into::<Element>().ok()?;
    if row.next_element_sibling().is_some() {
        let rest = section.clone_node().ok()?.dyn_into::<Element>().ok()?;
        while let Some(node) = row.next_sibling() {
            rest.append_child(&node).ok()?;
        }
        // A section that is itself a copy continues the rows above it.
        let above =
            u32::from(section.class_list().contains(SPLIT_ODD)) + section.child_element_count();
        rest.class_list().add_1(SPLIT).ok()?;
        rest.class_list()
            .toggle_with_force(SPLIT_ODD, above % 2 == 1)
            .ok()?;
        below.append_child(&rest).ok()?;
    }
    while let Some(node) = section.next_sibling() {
        below.append_child(&node).ok()?;
    }

    // A copy of a table split before is a split part as well.
    below.class_list().remove_1(SPLIT_TOP).ok()?;
    below.class_list().add_1(SPLIT).ok()?;
    parent
        .insert_before(&below, table.next_sibling().as_ref())
        .ok()?;
    drop(table.class_list().add_1(SPLIT_TOP));
    pin(table, &widths);
    pin(&below, &widths);

    Some(())
}

/// Return the computed `width` of each cell of `row`, which is the width of the
/// cell's column, or an empty list when a width can't be read.
fn column_widths(row: &Element) -> Vec<String> {
    let Some(window) = web_sys::window() else {
        return vec![];
    };

    elements(row)
        .iter()
        .map(|cell| {
            let style = window.get_computed_style(cell).ok().flatten()?;
            style.get_property_value("width").ok()
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// Set `widths` as the minimum widths of the columns of `table`, on the cells
/// of its first row.
///
/// Each of `widths` is a computed `width` ([`column_widths`]), which measures
/// the same box of a cell (`box-sizing`) as the `min-width` set from it.
fn pin(table: &Element, widths: &[String]) {
    let Some(row) = table.query_selector(ROW).ok().flatten() else {
        return;
    };

    for (cell, width) in elements(&row).iter().zip(widths) {
        if let Some(cell) = cell.dyn_ref::<HtmlElement>() {
            // A cell that can't take the width leaves its column to the
            // browser, which sizes it by what this part of the table holds.
            drop(cell.style().set_property(MIN_WIDTH, width));
        }
    }
}

/// Remove the minimum widths [`pin`] set on the columns of `table`, unless
/// `table` is still a part of a split table.
fn unpin(table: &Element) {
    if !is_table(table) || is_part(table) {
        return;
    }
    let Ok(cells) = table.query_selector_all("th, td") else {
        return;
    };

    for cell in (0..cells.length()).filter_map(|index| cells.item(index)) {
        if let Some(cell) = cell.dyn_ref::<HtmlElement>() {
            drop(cell.style().remove_property(MIN_WIDTH));
        }
    }
}

/// Return whether `block` is a part of a split code block or table.
fn is_part(block: &Element) -> bool {
    let classes = block.class_list();

    classes.contains(SPLIT) || classes.contains(SPLIT_TOP)
}

/// Return the element children of `parent`, in document order.
fn elements(parent: &Element) -> Vec<Element> {
    let mut found = vec![];
    let mut next = parent.first_element_child();
    while let Some(element) = next {
        next = element.next_element_sibling();
        found.push(element);
    }

    found
}

/// Rejoin every split code block and table in `pane` that no longer has a
/// [`SPLITS`] element seated between its parts.
///
/// Returns `true` if any block was rejoined (which moves DOM nodes and requires
/// repainting highlights).
#[expect(
    clippy::must_use_candidate,
    reason = "called to change the DOM, as `take` is; the result only reports whether it did"
)]
pub fn mend(pane: &Element) -> bool {
    let Ok(found) = pane.query_selector_all(&format!("pre.{SPLIT}, table.{SPLIT}")) else {
        return false;
    };

    let mut joined = vec![];
    for below in (0..found.length()).filter_map(|index| found.item(index)) {
        let Some(below) = below.dyn_ref::<Element>() else {
            continue;
        };
        let mut splits = false;
        let mut previous = below.previous_element_sibling();
        while let Some(element) = previous.clone().filter(|element| plain(element)) {
            splits |= element.class_list().contains(SPLITS);
            previous = element.previous_element_sibling();
        }
        let Some(above) = previous.filter(|_| !splits) else {
            continue;
        };
        if !join(&above, below) {
            continue;
        }

        below.remove();
        joined.push(above);
    }
    if joined.is_empty() {
        return false;
    }

    mark_tops(pane);
    for block in &joined {
        unpin(block);
    }

    true
}

/// Move the contents of `below`, the lower part of a split code block or table,
/// back into `above`, the part before it.
///
/// Returns `false`, moving nothing, when the two are not parts of one code
/// block or one table.
fn join(above: &Element, below: &Element) -> bool {
    if let Some((into, from)) = code_of(above).zip(code_of(below)) {
        move_children(&from, &into);
        return true;
    }
    if is_table(above) && is_table(below) {
        join_tables(above, below);
        return true;
    }

    false
}

/// Move the contents of the table `below` back into the table `above`, the part
/// before it.
///
/// The rows of a section copied when the table was split ([`SPLIT`]) move back
/// into the last section of `above`, which they were split from, and every
/// other node moves as it is.
fn join_tables(above: &Element, below: &Element) {
    // Read before any section moves into `above` and becomes its last.
    let last = above.last_element_child();

    while let Some(node) = below.first_child() {
        let copied = node
            .dyn_ref::<Element>()
            .filter(|section| section.class_list().contains(SPLIT));
        match copied.zip(last.as_ref()) {
            Some((section, into)) => {
                move_children(section, into);
                section.remove();
            }
            // A node that can't be moved would be the first child again.
            None if above.append_child(&node).is_err() => return,
            None => {}
        }
    }
}

/// Move every child of `from` to the end of `into`.
fn move_children(from: &Node, into: &Node) {
    while let Some(child) = from.first_child() {
        // A child that can't be moved would be the first child again.
        if into.append_child(&child).is_err() {
            return;
        }
    }
}

/// The code element of the code block `pre`.
fn code_of(pre: &Element) -> Option<Element> {
    if pre.tag_name() != "PRE" {
        return None;
    }

    pre.query_selector(":scope > code").ok().flatten()
}

/// Update the [`SPLIT_TOP`] class on every `<pre>` and `<table>` in `pane` so
/// only blocks followed by a [`SPLIT`] continuation carry it.
fn mark_tops(pane: &Element) {
    let Ok(found) = pane.query_selector_all("pre, table") else {
        return;
    };

    for block in (0..found.length()).filter_map(|index| found.item(index)) {
        let Some(block) = block.dyn_ref::<Element>() else {
            continue;
        };
        let mut next = block.next_element_sibling();
        while let Some(element) = next.as_ref().filter(|element| plain(element)) {
            next = element.next_element_sibling();
        }
        let top = next.is_some_and(|next| next.class_list().contains(SPLIT));
        drop(block.class_list().toggle_with_force(SPLIT_TOP, top));
    }
}

/// Move `host` out of the file's text, to the end of `home`, unless it is
/// there.
pub fn park(host: &Element, home: &Element) {
    let home: &Node = home;
    if host.parent_node().as_ref() == Some(home) {
        return;
    }

    drop(home.append_child(host));
}
