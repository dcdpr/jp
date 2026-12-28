use pretty_assertions::assert_eq;

use super::*;
use crate::route::ReviewView;

fn lines(first: u32, last: u32) -> Lines {
    Lines { first, last }
}

/// A range names the lines it reaches into, whatever columns it starts and ends
/// at.
#[test]
fn an_anchors_range_reaches_into_whole_lines() {
    assert_eq!(Lines::of("3"), Some(lines(3, 3)));
    assert_eq!(Lines::of("3-5"), Some(lines(3, 5)));
    assert_eq!(Lines::of("3:21-3:29"), Some(lines(3, 3)));
    assert_eq!(Lines::of("3:2-5:4"), Some(lines(3, 5)));

    assert_eq!(Lines::of(""), None);
    assert_eq!(Lines::of("three"), None);
    assert_eq!(Lines::of("0"), None, "lines are numbered from 1");
    assert_eq!(Lines::of("5-3"), None);
}

#[test]
fn a_fragment_names_one_line_or_a_run_of_them() {
    assert_eq!(lines(161, 161).fragment(), "L161");
    assert_eq!(lines(3, 5).fragment(), "L3-L5");

    assert_eq!(Lines::parse("L161"), Some(lines(161, 161)));
    assert_eq!(Lines::parse("L3-L5"), Some(lines(3, 5)));
}

/// A heading's anchor is lowercase, so none reads as lines.
#[test]
fn any_other_fragment_names_no_lines() {
    assert_eq!(Lines::parse(""), None);
    assert_eq!(Lines::parse("commenting"), None);
    assert_eq!(Lines::parse("l161"), None);
    assert_eq!(Lines::parse("L"), None);
    assert_eq!(Lines::parse("L0"), None);
    assert_eq!(Lines::parse("L3-5"), None);
    assert_eq!(Lines::parse("L5-L3"), None);
}

#[test]
fn a_link_to_lines_names_them_after_the_pages_location() {
    let file = Route::Review(ReviewView {
        file: Some("docs/a.md".to_owned()),
        version: Some(4),
        ..ReviewView::of("R-1h4k2m9")
    });
    let review = Route::Review(ReviewView::of("R-1h4k2m9"));

    assert_eq!(
        lines(161, 161).href(&file),
        "/reviews/R-1h4k2m9?file=docs/a.md&version=4#L161"
    );
    assert_eq!(lines(3, 5).href(&review), "/reviews/R-1h4k2m9#L3-L5");
}

/// The source holds lines 1 to 5: `one`, `two`, `three`, `four`, and the empty
/// line after the last line ending.
#[test]
fn lines_cover_their_text_without_the_last_line_ending() {
    let source = "one\ntwo\r\nthree\rfour\n";

    assert_eq!(lines(1, 1).bytes(source), Some([0, 3]));
    assert_eq!(lines(2, 3).bytes(source), Some([4, 14]));
    assert_eq!(lines(4, 4).bytes(source), Some([15, 19]));
    assert_eq!(lines(5, 5).bytes(source), Some([20, 20]));
    assert_eq!(lines(1, 5).bytes(source), Some([0, 20]));
}

#[test]
fn lines_the_file_does_not_have_cover_nothing() {
    let source = "one\ntwo";

    assert_eq!(lines(2, 2).bytes(source), Some([4, 7]));
    assert_eq!(lines(3, 3).bytes(source), None);
    assert_eq!(lines(2, 3).bytes(source), None);
    assert_eq!(lines(1, 1).bytes(""), Some([0, 0]));
}

/// `é` takes two bytes, so line 2 starts at byte 3.
#[test]
fn a_line_starts_at_its_byte_offset_after_wider_characters() {
    assert_eq!(lines(2, 2).bytes("é\nb"), Some([3, 4]));
}
