use pretty_assertions::assert_eq;

use super::*;

const NONE: [&str; 0] = [];

#[test]
fn notes_added_or_removed_trailing_line_ending() {
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())"), NONE);
    assert_eq!(
        line_ending_notes("return Ok(())\n", "return Err(())\n"),
        NONE
    );
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())\n"), [
        "\\ Adds a trailing line ending"
    ]);
    assert_eq!(line_ending_notes("return Ok(())", "return Ok(())\r\n"), [
        "\\ Adds a trailing line ending"
    ]);
    assert_eq!(line_ending_notes("return Ok(())\n", "return Ok(())"), [
        "\\ Removes the trailing line ending"
    ]);
    assert_eq!(line_ending_notes("gone\n", ""), [
        "\\ Removes the trailing line ending"
    ]);
}

#[test]
fn notes_crlf_and_lf_changes() {
    assert_eq!(line_ending_notes("a\r\nb", "a\nb"), ["\\ Changes line \
                                                      endings from CRLF \
                                                      to LF"]);
    assert_eq!(line_ending_notes("a\nb", "a\r\nb\r\n"), [
        "\\ Adds a trailing line ending",
        "\\ Changes line endings from LF to CRLF"
    ]);
    assert_eq!(line_ending_notes("a\r\nb\r\n", "a\r\nb\n"), ["\\ Changes \
                                                              line endings \
                                                              from CRLF to \
                                                              mixed CRLF \
                                                              and LF"]);
    assert_eq!(line_ending_notes("a\r\nb", "a\r\nc"), NONE);
}

#[test]
fn ignores_line_ending_style_when_either_side_has_no_newlines() {
    assert_eq!(line_ending_notes("a b", "a\nb"), NONE);
    assert_eq!(line_ending_notes("a\nb", "a b"), NONE);
    assert_eq!(line_ending_notes("", ""), NONE);
}
