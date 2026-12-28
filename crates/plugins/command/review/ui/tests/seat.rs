//! The composer's element seated in a rendered file, in a real DOM, in a
//! headless browser.
//!
//! Run with `cargo test --target wasm32-unknown-unknown --test seat`, and
//! `wasm-bindgen-test-runner` as the target's runner; the host has no DOM, and
//! builds this file empty.

#![cfg(target_arch = "wasm32")]

use jp_review_ui::seat::{Order, Seat, end, mend, park, take, under, under_part};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{Document, Element, HtmlElement};

wasm_bindgen_test_configure!(run_in_browser);

/// `First.` and `Second.`, two paragraphs, as `md-html` renders each.
const PARAGRAPHS: &str = "First.\n\nSecond.\n";

const FIRST: &str = r#"<p><span data-s="0" data-e="6">First.</span></p>"#;

const SECOND: &str = r#"<p><span data-s="8" data-e="15">Second.</span></p>"#;

/// A list of `One`, holding a list of `Inner`, and `Two`.
const LIST: &str = "- One\n  - Inner\n- Two\n";

/// [`LIST`] rendered, each item named by a class.
///
/// The tests share one page, so an item is looked up in its own pane.
const LIST_HTML: &str = concat!(
    r#"<ul><li class="one"><span data-s="2" data-e="5">One</span>"#,
    r#"<ul><li class="inner"><span data-s="10" data-e="15">Inner</span></li></ul></li>"#,
    r#"<li class="two"><span data-s="18" data-e="21">Two</span></li></ul>"#,
);

fn document() -> Document {
    web_sys::window().unwrap().document().unwrap()
}

/// A file pane holding `blocks`, each the HTML of one block of the file.
fn pane(blocks: &[&str]) -> Element {
    let pane = document().create_element("div").unwrap();
    for block in blocks {
        pane.insert_adjacent_html(
            "beforeend",
            &format!(r#"<div class="jp-text">{block}</div>"#),
        )
        .unwrap();
    }
    document().body().unwrap().append_child(&pane).unwrap();

    pane
}

/// An element to seat, holding a field, in a home of its own outside any file.
fn host() -> (Element, Element) {
    let home = document().create_element("div").unwrap();
    home.set_inner_html(r#"<div class="host"><textarea></textarea></div>"#);
    document().body().unwrap().append_child(&home).unwrap();
    let host = home.first_element_child().unwrap();

    (home, host)
}

/// The children of `parent`, each as its tag and class.
fn children(parent: &Element) -> Vec<String> {
    let mut found = vec![];
    let mut next = parent.first_element_child();
    while let Some(child) = next {
        found.push(format!("{}.{}", child.tag_name(), child.class_name()));
        next = child.next_element_sibling();
    }

    found
}

#[wasm_bindgen_test]
fn under_a_paragraph_is_after_its_block() {
    let pane = pane(&[FIRST, SECOND]);
    let (_home, host) = host();

    // `First`, without its full stop.
    let seat = under(&pane, PARAGRAPHS, [0, 5]).unwrap();
    take(&host, &seat, Order::First);

    assert_eq!(children(&pane), ["DIV.jp-text", "DIV.host", "DIV.jp-text"]);
}

/// The end of a range decides: one from the first paragraph into the second
/// sits under the second.
#[wasm_bindgen_test]
fn under_a_range_across_blocks_is_after_the_last() {
    let pane = pane(&[FIRST, SECOND]);
    let (_home, host) = host();

    let seat = under(&pane, PARAGRAPHS, [2, 12]).unwrap();
    take(&host, &seat, Order::First);

    assert_eq!(children(&pane), ["DIV.jp-text", "DIV.jp-text", "DIV.host"]);
}

/// A list is one block, however long: the seat is in the item, under its own
/// text and over the list nested in it.
#[wasm_bindgen_test]
fn under_a_list_items_text_is_inside_the_item_before_its_nested_list() {
    let pane = pane(&[LIST_HTML]);
    let (_home, host) = host();

    let seat = under(&pane, LIST, [2, 5]).unwrap();
    take(&host, &seat, Order::First);

    let one = pane.query_selector(".one").unwrap().unwrap();
    assert_eq!(children(&one), ["SPAN.", "DIV.host", "UL."]);
}

#[wasm_bindgen_test]
fn under_a_nested_items_text_is_at_the_end_of_that_item() {
    let pane = pane(&[LIST_HTML]);
    let (_home, host) = host();

    let seat = under(&pane, LIST, [10, 15]).unwrap();
    take(&host, &seat, Order::First);

    let inner = pane.query_selector(".inner").unwrap().unwrap();
    assert_eq!(children(&inner), ["SPAN.", "DIV.host"]);
}

/// The read marker of a blank line goes under the text before it, which is what
/// was read: the blank line between the paragraphs is line 2, bytes 7 to 7.
#[wasm_bindgen_test]
fn the_text_up_to_a_blank_line_ends_in_the_block_before_it() {
    let pane = pane(&[FIRST, SECOND]);
    let (_home, host) = host();

    assert_eq!(under(&pane, PARAGRAPHS, [7, 7]), None, "the line alone");
    let seat = under(&pane, PARAGRAPHS, [0, 7]).unwrap();
    take(&host, &seat, Order::Last);

    assert_eq!(children(&pane), ["DIV.jp-text", "DIV.host", "DIV.jp-text"]);
}

/// `line one` is bytes 8 to 16 of a fenced block whose text runs to byte 36.
#[wasm_bindgen_test]
fn a_line_inside_a_code_block_seats_after_the_block_that_runs_past_it() {
    let html = concat!(
        r#"<pre><code class="language-rust"><span data-s="8" data-e="16">line one</span>"#,
        "\n",
        r#"<span data-s="17" data-e="25">line two</span>"#,
        "\n",
        r#"<span data-s="26" data-e="36">line three</span>"#,
        "\n</code></pre>",
    );
    let source = "```rust\nline one\nline two\nline three\n```\n\nNext\n";
    let next = r#"<p><span data-s="42" data-e="46">Next</span></p>"#;
    let pane = pane(&[html, next]);
    let (_home, host) = host();

    let seat = under(&pane, source, [0, 16]).unwrap();
    take(&host, &seat, Order::Last);

    assert_eq!(children(&pane), ["DIV.jp-text", "DIV.host", "DIV.jp-text"]);
    assert_eq!(end(&seat), Some(36), "past the line read, which ends at 16");
}

/// A code block of three lines, `line one` to `line three`, and a paragraph
/// after it.
const CODE_SOURCE: &str = "```rust\nline one\nline two\nline three\n```\n\nNext\n";

const CODE_HTML: &str = concat!(
    r#"<pre><code class="language-rust"><span data-s="8" data-e="16">line one</span>"#,
    "\n",
    r#"<span data-s="17" data-e="25">line two</span>"#,
    "\n",
    r#"<span data-s="26" data-e="36">line three</span>"#,
    "\n</code></pre>",
);

const NEXT: &str = r#"<p><span data-s="42" data-e="46">Next</span></p>"#;

/// The text of each line of each code block in `pane`, block by block.
fn code_lines(pane: &Element) -> Vec<String> {
    let found = pane.query_selector_all("code").unwrap();
    (0..found.length())
        .map(|index| found.item(index).unwrap().text_content().unwrap())
        .collect()
}

/// A comment on the first line sits under it, the rest of the block under the
/// comment, and the block is whole again once the comment is put away.
#[wasm_bindgen_test]
fn under_a_line_of_a_code_block_splits_the_block_until_parked() {
    let pane = pane(&[CODE_HTML, NEXT]);
    let (home, host) = seated("thread");

    let seat = under_part(&pane, CODE_SOURCE, [8, 16]).unwrap();
    assert!(matches!(seat, Seat::Line { .. }));
    assert_eq!(end(&seat), Some(16));
    assert!(take(&host, &seat, Order::First), "split");
    assert!(!mend(&pane), "the comment keeps it split");

    let block = pane.first_element_child().unwrap();
    assert_eq!(children(&block), [
        "PRE.jp-split-top",
        "DIV.jp-plain thread jp-splits",
        "PRE.jp-split"
    ]);
    assert_eq!(code_lines(&pane), ["line one\n", "line two\nline three\n"]);

    park(&host, &home);
    assert!(mend(&pane), "joined");

    assert_eq!(children(&block), ["PRE."]);
    assert_eq!(code_lines(&pane), ["line one\nline two\nline three\n"]);
}

/// `x`, a list item holding a code block of two lines, `a` and `b`.
const ITEM_SOURCE: &str = "- x\n  ```\n  a\n  b\n  ```\n";

const ITEM_HTML: &str = concat!(
    r#"<ul><li class="item"><span data-s="2" data-e="3">x</span>"#,
    r#"<pre><code><span data-s="12" data-e="13">a</span>"#,
    "\n",
    r#"<span data-s="16" data-e="17">b</span>"#,
    "\n</code></pre></li></ul>",
);

/// A code block in a list item is split in the item, as one at the top of the
/// file is in its block.
#[wasm_bindgen_test]
fn a_code_block_in_a_list_item_splits_inside_the_item() {
    let pane = pane(&[ITEM_HTML]);
    let (_home, host) = seated("thread");

    take(
        &host,
        &under_part(&pane, ITEM_SOURCE, [12, 13]).unwrap(),
        Order::First,
    );

    let item = pane.query_selector(".item").unwrap().unwrap();
    assert_eq!(children(&item), [
        "SPAN.",
        "PRE.jp-split-top",
        "DIV.jp-plain thread jp-splits",
        "PRE.jp-split"
    ]);
    assert_eq!(code_lines(&pane), ["a\n", "b\n"]);
}

/// A highlighted line's tokens sit in spans of the grammar's scopes; the line
/// still splits off whole.
#[wasm_bindgen_test]
fn a_highlighted_code_block_splits_between_its_lines() {
    let html = concat!(
        r#"<pre><code class="language-rust hl"><span class="hl-source hl-rust">"#,
        r#"<span class="hl-storage hl-type hl-rust"><span data-s="8" data-e="11">let</span></span>"#,
        r#"<span data-s="11" data-e="16"> one;</span></span>"#,
        "\n",
        r#"<span class="hl-source hl-rust"><span data-s="17" data-e="25">line two</span></span>"#,
        "\n</code></pre>",
    );
    let source = "```rust\nlet one;\nline two\n```\n";
    let pane = pane(&[html]);
    let (_home, host) = seated("thread");

    // `let`, the first token of the first line.
    let seat = under_part(&pane, source, [8, 11]).unwrap();
    assert_eq!(end(&seat), Some(16), "the whole first line");
    assert!(take(&host, &seat, Order::First));

    assert_eq!(code_lines(&pane), ["let one;\n", "line two\n"]);
}

/// Seated again under the same line, the comment stays where it is, and the
/// block stays split once.
#[wasm_bindgen_test]
fn a_split_block_is_split_once_however_often_the_seat_is_taken() {
    let pane = pane(&[CODE_HTML, NEXT]);
    let (_home, host) = seated("thread");

    for _ in 0..3 {
        take(
            &host,
            &under_part(&pane, CODE_SOURCE, [8, 16]).unwrap(),
            Order::First,
        );
        mend(&pane);
    }

    assert_eq!(code_lines(&pane), ["line one\n", "line two\nline three\n"]);
}

/// Moving to another line of the block splits it there instead.
#[wasm_bindgen_test]
fn moving_to_another_line_splits_the_block_there() {
    let pane = pane(&[CODE_HTML, NEXT]);
    let (_home, host) = seated("thread");
    take(
        &host,
        &under_part(&pane, CODE_SOURCE, [8, 16]).unwrap(),
        Order::First,
    );
    mend(&pane);

    take(
        &host,
        &under_part(&pane, CODE_SOURCE, [17, 25]).unwrap(),
        Order::First,
    );
    mend(&pane);

    assert_eq!(code_lines(&pane), ["line one\nline two\n", "line three\n"]);
}

/// The last line has nothing of the block under it to split off.
#[wasm_bindgen_test]
fn under_the_last_line_of_a_code_block_is_after_the_block() {
    let pane = pane(&[CODE_HTML, NEXT]);

    let seat = under_part(&pane, CODE_SOURCE, [26, 36]).unwrap();

    assert!(matches!(seat, Seat::Block(_)));
}

/// The read line keeps no block split: once the comment that split it leaves,
/// the block is joined and the read line sits after it.
#[wasm_bindgen_test]
fn what_else_sits_in_a_split_block_does_not_keep_it_split() {
    let pane = pane(&[CODE_HTML, NEXT]);
    let (home, thread) = seated("thread");
    let (_other, line) = seated("line");
    take(
        &thread,
        &under_part(&pane, CODE_SOURCE, [8, 16]).unwrap(),
        Order::First,
    );
    take(
        &line,
        &under(&pane, CODE_SOURCE, [0, 16]).unwrap(),
        Order::Last,
    );
    mend(&pane);

    park(&thread, &home);
    mend(&pane);

    assert_eq!(children(&pane), [
        "DIV.jp-text",
        "DIV.jp-plain line",
        "DIV.jp-text"
    ]);
    assert_eq!(code_lines(&pane), ["line one\nline two\nline three\n"]);
}

/// A table of a header row, `h`, and three rows, `a` to `c`.
const TABLE_SOURCE: &str = "| h |\n| - |\n| a |\n| b |\n| c |\n";

/// [`TABLE_SOURCE`], as `md-html` renders it.
const TABLE_HTML: &str = concat!(
    "<table>\n<thead>\n<tr>\n",
    r#"<th><span data-s="2" data-e="3">h</span></th>"#,
    "\n</tr>\n</thead>\n<tbody>\n<tr>\n",
    r#"<td><span data-s="14" data-e="15">a</span></td>"#,
    "\n</tr>\n<tr>\n",
    r#"<td><span data-s="20" data-e="21">b</span></td>"#,
    "\n</tr>\n<tr>\n",
    r#"<td><span data-s="26" data-e="27">c</span></td>"#,
    "\n</tr>\n</tbody>\n</table>",
);

/// The text of the rows of each table in `pane`, table by table.
fn table_rows(pane: &Element) -> Vec<String> {
    let tables = pane.query_selector_all("table").unwrap();
    (0..tables.length())
        .map(|index| {
            let table: Element = tables.item(index).unwrap().unchecked_into();
            let rows = table.query_selector_all("tr").unwrap();
            (0..rows.length())
                .map(|index| {
                    let text = rows.item(index).unwrap().text_content().unwrap();
                    text.trim().to_owned()
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[wasm_bindgen_test]
fn under_a_row_of_a_table_splits_the_table_until_parked() {
    let pane = pane(&[TABLE_HTML]);
    let (home, host) = seated("thread");

    let seat = under_part(&pane, TABLE_SOURCE, [14, 15]).unwrap();
    assert!(matches!(seat, Seat::Row { .. }));
    assert_eq!(end(&seat), Some(15));
    assert!(take(&host, &seat, Order::First), "split");
    assert!(!mend(&pane), "the comment keeps it split");

    let block = pane.first_element_child().unwrap();
    assert_eq!(children(&block), [
        "TABLE.jp-split-top",
        "DIV.jp-plain thread jp-splits",
        "TABLE.jp-split"
    ]);
    assert_eq!(table_rows(&pane), ["h a", "b c"]);

    park(&host, &home);
    assert!(mend(&pane), "joined");

    assert_eq!(children(&block), ["TABLE."]);
    assert_eq!(table_rows(&pane), ["h a b c"]);
}

#[wasm_bindgen_test]
fn under_the_header_row_the_body_moves_whole() {
    let pane = pane(&[TABLE_HTML]);
    let (home, host) = seated("thread");

    take(
        &host,
        &under_part(&pane, TABLE_SOURCE, [2, 3]).unwrap(),
        Order::First,
    );

    assert_eq!(table_rows(&pane), ["h", "a b c"]);
    let below = pane.query_selector("table.jp-split").unwrap().unwrap();
    assert_eq!(children(&below), ["TBODY."]);

    park(&host, &home);
    mend(&pane);

    let table = pane.query_selector("table").unwrap().unwrap();
    assert_eq!(children(&table), ["THEAD.", "TBODY."]);
    assert_eq!(table_rows(&pane), ["h a b c"]);
}

#[wasm_bindgen_test]
fn under_the_last_row_of_a_table_is_after_the_table() {
    let pane = pane(&[TABLE_HTML]);

    let seat = under_part(&pane, TABLE_SOURCE, [26, 27]).unwrap();

    assert!(matches!(seat, Seat::Block(_)));
}

#[wasm_bindgen_test]
fn moving_to_another_row_splits_the_table_there() {
    let pane = pane(&[TABLE_HTML]);
    let (_home, host) = seated("thread");
    let sit = |bytes: [usize; 2]| {
        take(
            &host,
            &under_part(&pane, TABLE_SOURCE, bytes).unwrap(),
            Order::First,
        );
        mend(&pane);
    };
    sit([14, 15]);

    sit([20, 21]);
    assert_eq!(table_rows(&pane), ["h a b", "c"]);

    sit([14, 15]);
    assert_eq!(table_rows(&pane), ["h a", "b c"]);

    sit([14, 15]);
    assert_eq!(table_rows(&pane), ["h a", "b c"], "split once");
}

#[wasm_bindgen_test]
fn split_table_lower_section_marks_odd_preceding_rows() {
    let pane = pane(&[TABLE_HTML]);
    let (_home, host) = seated("thread");
    let sit = |bytes: [usize; 2]| {
        take(
            &host,
            &under_part(&pane, TABLE_SOURCE, bytes).unwrap(),
            Order::First,
        );
        mend(&pane);

        let below = pane.query_selector("table.jp-split").unwrap().unwrap();
        children(&below)
    };

    assert_eq!(sit([14, 15]), ["TBODY.jp-split jp-split-odd"], "under `a`");
    assert_eq!(sit([20, 21]), ["TBODY.jp-split"], "under `b`");
}

#[wasm_bindgen_test]
fn split_table_parts_preserve_column_widths() {
    let pane = pane(&[TABLE_HTML]);
    let (home, host) = seated("thread");
    // The last row is the widest and moves to the lower half, so the upper half
    // only keeps the full width if column widths are locked before splitting.
    let widest = pane
        .query_selector("tbody tr:last-child span")
        .unwrap()
        .unwrap();
    widest.set_text_content(Some(&"wide".repeat(20)));
    let width = |selector: &str| {
        let cell = pane.query_selector(selector).unwrap().unwrap();
        cell.get_bounding_client_rect().width()
    };
    let whole = width("th");

    take(
        &host,
        &under_part(&pane, TABLE_SOURCE, [14, 15]).unwrap(),
        Order::First,
    );

    let upper = width("table.jp-split-top th");
    let lower = width("table.jp-split td");
    assert!((upper - whole).abs() < 0.5, "{upper} of {whole} above");
    assert!((lower - whole).abs() < 0.5, "{lower} of {whole} below");

    park(&host, &home);
    mend(&pane);

    let header: HtmlElement = pane.query_selector("th").unwrap().unwrap().unchecked_into();
    assert_eq!(header.style().get_property_value("min-width").unwrap(), "");
}

#[wasm_bindgen_test]
fn split_table_lower_half_starts_at_upper_scroll_position() {
    let pane = pane(&[TABLE_HTML]);
    let (_home, host) = seated("thread");
    // The test page loads no stylesheet, so make the table the horizontal
    // scroll container the review stylesheet makes it. The lower half is a
    // clone of the table element and gets the same inline styles.
    let table = pane.query_selector("table").unwrap().unwrap();
    table
        .set_attribute("style", "display: block; overflow-x: auto; width: 100px")
        .unwrap();
    let widest = pane
        .query_selector("tbody tr:last-child span")
        .unwrap()
        .unwrap();
    widest.set_text_content(Some(&"wide".repeat(40)));
    table.set_scroll_left(60);
    assert_eq!(table.scroll_left(), 60, "the table scrolls horizontally");

    take(
        &host,
        &under_part(&pane, TABLE_SOURCE, [14, 15]).unwrap(),
        Order::First,
    );

    let below = pane.query_selector("table.jp-split").unwrap().unwrap();
    assert_eq!((table.scroll_left(), below.scroll_left()), (60, 60));
}

#[wasm_bindgen_test]
fn bytes_with_no_text_drawn_have_no_seat() {
    let pane = pane(&[FIRST, SECOND]);

    assert_eq!(under(&pane, PARAGRAPHS, [6, 8]), None);
}

/// Moving an element takes the keyboard from the field in it, which would
/// happen under the reader's hands each time the page looked the seat up.
#[wasm_bindgen_test]
fn sitting_where_it_sits_already_keeps_the_keyboard_in_its_field() {
    let pane = pane(&[LIST_HTML, FIRST]);
    let (_home, host) = host();
    let field: HtmlElement = host.first_element_child().unwrap().unchecked_into();
    let focused = || document().active_element() == Some(field.clone().into());

    for (bytes, order) in [
        ([2, 5], Order::First),
        ([18, 21], Order::First),
        ([2, 5], Order::Last),
        ([18, 21], Order::Last),
    ] {
        let seat = under(&pane, LIST, bytes).unwrap();
        take(&host, &seat, order);
        field.focus().unwrap();
        assert!(focused(), "the field takes the keyboard");

        take(&host, &under(&pane, LIST, bytes).unwrap(), order);
        assert!(focused(), "seated again at {bytes:?}, {order:?}");
    }
}

/// An element seated in a file's text carries the class that says it is no part
/// of the text, as the composer's and the read line's both do.
fn seated(name: &str) -> (Element, Element) {
    let (home, host) = host();
    host.set_class_name(&format!("jp-plain {name}"));

    (home, host)
}

/// The composer and the read line can sit under the same block: the composer
/// right under the text it writes about, whichever took the seat first.
/// Looking a seat up again moves neither, which would take the keyboard from
/// the composer.
#[wasm_bindgen_test]
fn two_elements_share_a_seat_each_in_its_place() {
    let pane = pane(&[FIRST, SECOND]);
    let (_home, composer) = seated("composer");
    let (_other, line) = seated("line");
    let field: HtmlElement = composer.first_element_child().unwrap().unchecked_into();
    let seat = || under(&pane, PARAGRAPHS, [0, 5]).unwrap();

    take(&line, &seat(), Order::Last);
    take(&composer, &seat(), Order::First);
    field.focus().unwrap();
    take(&line, &seat(), Order::Last);
    take(&composer, &seat(), Order::First);

    assert_eq!(children(&pane), [
        "DIV.jp-text",
        "DIV.jp-plain composer",
        "DIV.jp-plain line",
        "DIV.jp-text"
    ]);
    assert_eq!(document().active_element(), Some(field.into()));
}

#[wasm_bindgen_test]
fn two_elements_share_a_seat_in_a_list_item() {
    let pane = pane(&[LIST_HTML]);
    let (_home, composer) = seated("composer");
    let (_other, line) = seated("line");
    let seat = || under(&pane, LIST, [2, 5]).unwrap();

    take(&composer, &seat(), Order::First);
    take(&line, &seat(), Order::Last);
    take(&composer, &seat(), Order::First);

    let one = pane.query_selector(".one").unwrap().unwrap();
    assert_eq!(children(&one), [
        "SPAN.",
        "DIV.jp-plain composer",
        "DIV.jp-plain line",
        "UL."
    ]);
}

/// A list item's own text ends before the lists nested in it, and what is
/// seated in the text is none of it.
#[wasm_bindgen_test]
fn the_text_over_a_seat_ends_where_the_block_or_the_items_own_text_does() {
    let paragraphs = pane(&[FIRST, SECOND]);
    let list = pane(&[LIST_HTML]);
    let (_home, host) = seated("note");
    host.set_inner_html(r#"<span data-s="0" data-e="99">A comment.</span>"#);
    take(&host, &under(&list, LIST, [2, 5]).unwrap(), Order::First);

    assert_eq!(
        end(&under(&paragraphs, PARAGRAPHS, [0, 2]).unwrap()),
        Some(6)
    );
    assert_eq!(end(&under(&list, LIST, [2, 3]).unwrap()), Some(5));
    assert_eq!(end(&under(&list, LIST, [10, 12]).unwrap()), Some(15));
}

#[wasm_bindgen_test]
fn parking_takes_it_out_of_the_file() {
    let pane = pane(&[FIRST, SECOND]);
    let (home, host) = host();
    take(
        &host,
        &under(&pane, PARAGRAPHS, [0, 5]).unwrap(),
        Order::First,
    );

    park(&host, &home);

    assert_eq!(children(&pane), ["DIV.jp-text", "DIV.jp-text"]);
    assert_eq!(children(&home), ["DIV.host"]);
}
