//! Where in a rendered file an element sits that is about a range of the file,
//! as the composer is while it writes about one: in the flow of the text, right
//! under the text the range ends in.
//!
//! Under a paragraph, a heading, a table, or a code block, that is after the
//! block.
//! In a list it is inside the list item the range ends in, under the item's own
//! text and over the lists nested in it: a list is one block however many items
//! it holds, and the end of a long one is far from most of its items.
//! [`under_line`] seats it in a code block itself, wherever the code block is,
//! under the line the range ends on, by splitting the code block in two there
//! ([`Seat::Line`]); [`mend`] joins the two parts again once nothing that split
//! them sits between them.
//!
//! The element is moved to its seat rather than drawn there, since the file's
//! text is HTML the server rendered, which each block holds as it came.
//! Elements can share a seat, each saying where among the others it sits
//! ([`Order`]).

use wasm_bindgen::JsCast;
use web_sys::{Element, Node};

use crate::highlight::{self, BLOCK, PLAIN};

/// The class of the second part of a split code block, under what sits in it.
pub const SPLIT: &str = "jp-split";

/// The class of the first part of a split code block, over what sits in it.
pub const SPLIT_TOP: &str = "jp-split-top";

/// The class of an element seated inside a code block, which keeps the block
/// split while it sits there.
const SPLITS: &str = "jp-splits";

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
    /// split there.
    Block(Element),

    /// Inside the code block `pre`, right after the line ending `ending`, with
    /// more lines of the code block after it.
    ///
    /// Taking the seat splits the code block there.
    Line { pre: Element, ending: Node },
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

/// The seat under the line of a code block the bytes `bytes` of `source` end
/// on, in the file drawn in `pane`, when lines of the code block follow it, or
/// when the code block is split right under it already; else the seat [`under`]
/// names.
#[must_use]
pub fn under_line(pane: &Element, source: &str, bytes: [usize; 2]) -> Option<Seat> {
    let element = last_element(pane, source, bytes)?;
    let Some((pre, ending)) = line_ending(&element) else {
        return seat_of(pane, &element);
    };
    if ending.next_sibling().is_some() {
        return Some(Seat::Line { pre, ending });
    }
    if pre.class_list().contains(SPLIT_TOP) {
        return Some(Seat::Block(pre));
    }

    seat_of(pane, &element)
}

/// The element the last text of the bytes `bytes` of `source` is drawn in, in
/// the file drawn in `pane`.
fn last_element(pane: &Element, source: &str, bytes: [usize; 2]) -> Option<Element> {
    let spans = highlight::spans(pane);
    let last = highlight::ranges(&spans, source, bytes).pop()?;

    highlight::element_of(&last.end_container().ok()?)
}

/// The seat under `element`, text of the file drawn in `pane`.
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
/// block, of the list item's own text, without the lists nested in it, or of
/// the line of a code block.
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

/// The code block `element` is a line or a token of a line of, and the text
/// node holding the line ending after it; `None` when `element` is no text of a
/// code block, or ends its code block's last line without a line ending.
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

/// Move `host` to `seat`, `order` among the elements seated there, unless it
/// sits there already.
///
/// Moving an element takes the keyboard from a field in it, so one that sits
/// where it should is left alone.
///
/// Returns whether a code block was split for it, which moves lines of the code
/// block to another element.
pub fn take(host: &Element, seat: &Seat, order: Order) -> bool {
    let split = match seat {
        Seat::Line { pre, ending } => split(pre, ending).is_some(),
        Seat::Item { .. } | Seat::Block(_) => false,
    };
    if split {
        drop(host.class_list().add_1(SPLITS));
    }

    let host: &Node = host;
    let is_seated = |node: &Node| node == host || plain(node);
    let (parent, end): (Option<Node>, Option<Node>) = match seat {
        Seat::Item { item, nested } => (Some(item.clone().into()), nested.clone().map(Into::into)),
        // Right after the first part of the code block, once split.
        Seat::Block(block) | Seat::Line { pre: block, .. } => {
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

/// Split the code block `pre` after the line ending `ending`: the lines after
/// it move to a copy of `pre` and its code, with no more of either, right after
/// `pre`.
///
/// `None`, and nothing split, when no line follows `ending`.
fn split(pre: &Element, ending: &Node) -> Option<()> {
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

/// Join each split code block in `pane` whose two parts nothing that split it
/// sits between any more, as once a comment's thread moved elsewhere.
///
/// Returns whether it joined any, which moves lines of a code block to another
/// element.
pub fn mend(pane: &Element) -> bool {
    let Ok(found) = pane.query_selector_all(&format!("pre.{SPLIT}")) else {
        return false;
    };

    let mut mended = false;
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
        let codes = previous.as_ref().and_then(code_of).zip(code_of(below));
        let (Some((above, from)), false) = (codes, splits) else {
            continue;
        };

        while let Some(line) = from.first_child() {
            drop(above.append_child(&line));
        }
        below.remove();
        mended = true;
    }
    if mended {
        mark_tops(pane);
    }

    mended
}

/// The code element of the code block `pre`.
fn code_of(pre: &Element) -> Option<Element> {
    if pre.tag_name() != "PRE" {
        return None;
    }

    pre.query_selector(":scope > code").ok().flatten()
}

/// Mark as the first part of a split code block each code block in `pane` that
/// has a split part after it, past what sits between them, and no other.
fn mark_tops(pane: &Element) {
    let Ok(found) = pane.query_selector_all("pre") else {
        return;
    };

    for pre in (0..found.length()).filter_map(|index| found.item(index)) {
        let Some(pre) = pre.dyn_ref::<Element>() else {
            continue;
        };
        let mut next = pre.next_element_sibling();
        while let Some(element) = next.as_ref().filter(|element| plain(element)) {
            next = element.next_element_sibling();
        }
        let top = next.is_some_and(|next| next.class_list().contains(SPLIT));
        drop(pre.class_list().toggle_with_force(SPLIT_TOP, top));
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
