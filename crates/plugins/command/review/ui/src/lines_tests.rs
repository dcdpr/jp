use pretty_assertions::assert_eq;

use super::*;
use crate::route::ReviewView;

fn lines(first: u32, last: u32) -> Lines {
    Lines { first, last }
}

#[test]
fn from_range_extracts_whole_line_bounds() {
    assert_eq!(Lines::from_range("3"), Some(lines(3, 3)));
    assert_eq!(Lines::from_range("3-5"), Some(lines(3, 5)));
    assert_eq!(Lines::from_range("3:21-3:29"), Some(lines(3, 3)));
    assert_eq!(Lines::from_range("3:2-5:4"), Some(lines(3, 5)));

    assert_eq!(Lines::from_range(""), None);
    assert_eq!(Lines::from_range("three"), None);
    assert_eq!(Lines::from_range("0"), None, "lines are 1-based");
    assert_eq!(Lines::from_range("5-3"), None);
}

#[test]
fn fragment_formats_and_parses_line_ranges() {
    assert_eq!(lines(161, 161).fragment(), "L161");
    assert_eq!(lines(3, 5).fragment(), "L3-L5");

    assert_eq!(Lines::from_fragment("L161"), Some(lines(161, 161)));
    assert_eq!(Lines::from_fragment("L3-L5"), Some(lines(3, 5)));
}

#[test]
fn from_fragment_rejects_non_line_fragments() {
    assert_eq!(Lines::from_fragment(""), None);
    assert_eq!(Lines::from_fragment("commenting"), None);
    assert_eq!(Lines::from_fragment("l161"), None);
    assert_eq!(Lines::from_fragment("L"), None);
    assert_eq!(Lines::from_fragment("L0"), None);
    assert_eq!(Lines::from_fragment("L3-5"), None);
    assert_eq!(Lines::from_fragment("L5-L3"), None);
}

#[test]
fn href_appends_line_fragment_to_route() {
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

#[test]
fn bytes_covers_lines_excluding_trailing_newline() {
    let source = "one\ntwo\r\nthree\rfour\n";

    assert_eq!(lines(1, 1).bytes(source), Some([0, 3]));
    assert_eq!(lines(2, 3).bytes(source), Some([4, 14]));
    assert_eq!(lines(4, 4).bytes(source), Some([15, 19]));
    assert_eq!(lines(5, 5).bytes(source), Some([20, 20]));
    assert_eq!(lines(1, 5).bytes(source), Some([0, 20]));
}

#[test]
fn bytes_returns_none_for_out_of_range_lines() {
    let source = "one\ntwo";

    assert_eq!(lines(2, 2).bytes(source), Some([4, 7]));
    assert_eq!(lines(3, 3).bytes(source), None);
    assert_eq!(lines(2, 3).bytes(source), None);
    assert_eq!(lines(1, 1).bytes(""), Some([0, 0]));
}

#[test]
fn bytes_uses_utf8_byte_offsets_for_multibyte_chars() {
    assert_eq!(lines(2, 2).bytes("é\nb"), Some([3, 4]));
}
