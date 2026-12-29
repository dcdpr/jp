use pretty_assertions::assert_eq;

use super::*;

const NONE: [&str; 0] = [];

/// A replacement that ends its last line where the text it replaces doesn't, or
/// the reverse, says so; one that agrees with it says nothing.
#[test]
fn a_line_ending_added_or_removed_at_the_end_is_noted() {
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())"), NONE);
    assert_eq!(
        line_ending_notes("return Ok(())\n", "return Err(())\n"),
        NONE
    );
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())\n"), [
        "\\ Adds a line ending at the end"
    ]);
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())\r\n"), [
        "\\ Adds a line ending at the end"
    ]);
    assert_eq!(line_ending_notes("return Ok(())\n", "return Ok(())"), [
        "\\ Removes the line ending at the end"
    ]);
    assert_eq!(line_ending_notes("gone\n", ""), [
        "\\ Removes the line ending at the end"
    ]);
}

/// A replacement whose lines end otherwise than those it replaces says so,
/// after any note on its last line.
#[test]
fn a_change_between_crlf_and_lf_is_noted() {
    assert_eq!(line_ending_notes("a\r\nb", "a\nb"), ["\\ Changes line \
                                                      endings from CRLF \
                                                      to LF"]);
    assert_eq!(line_ending_notes("a\nb", "a\r\nb\r\n"), [
        "\\ Adds a line ending at the end",
        "\\ Changes line endings from LF to CRLF"
    ]);
    assert_eq!(line_ending_notes("a\r\nb\r\n", "a\r\nb\n"), ["\\ Changes \
                                                              line endings \
                                                              from CRLF to \
                                                              mixed CRLF \
                                                              and LF"]);
    assert_eq!(line_ending_notes("a\r\nb", "a\r\nc"), NONE);
}

/// A range on one line holds no line ending, so a replacement of several lines
/// changes none.
#[test]
fn text_without_line_endings_has_none_to_change() {
    assert_eq!(line_ending_notes("a b", "a\nb"), NONE);
    assert_eq!(line_ending_notes("a\nb", "a b"), NONE);
    assert_eq!(line_ending_notes("", ""), NONE);
}
