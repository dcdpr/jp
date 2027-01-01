use pretty_assertions::assert_eq;

use super::*;

#[test]
fn records_line_start_byte_offsets() {
    let source = Source::new("ab\n\ncé\n");

    assert_eq!(source.lines, ["ab", "", "cé", ""]);
    assert_eq!(
        [
            source.line_start(0),
            source.line_start(1),
            source.line_start(2),
            source.line_start(3)
        ],
        [0, 3, 4, 8]
    );
}

#[test]
fn maps_byte_offsets_to_line_indices() {
    let source = Source::new("ab\n\ncd\n");

    assert_eq!([0, 2, 3, 4, 6, 7].map(|offset| source.line_of(offset)), [
        0, 0, 1, 2, 2, 3
    ]);
}
