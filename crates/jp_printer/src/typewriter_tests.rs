use super::*;

/// Reassemble the input from what the iterator yields, alongside the characters
/// it marked visual.
fn split(input: &str) -> (String, String) {
    let mut all = String::new();
    let mut visual = String::new();
    for (c, is_visual) in VisibleCharsIterator::new(input) {
        all.push(c);
        if is_visual {
            visual.push(c);
        }
    }
    (all, visual)
}

/// The typewriter writes the terminal stream out of exactly what this iterator
/// yields, so every character of the input has to come back — including the
/// ones that carry no width.
#[test]
fn every_character_is_yielded() {
    // An OSC closed with a String Terminator (`ESC \`), which is how a
    // hyperlink written by anything other than `jp_term::osc` ends.
    let (all, visual) = split("a\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\b");
    assert_eq!(all, "a\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\b");
    assert_eq!(visual, "alinkb");
}

#[test]
fn an_osc_closed_with_bel_is_unchanged() {
    let (all, visual) = split("a\x1b]8;;url\x07link\x1b]8;;\x07b");
    assert_eq!(all, "a\x1b]8;;url\x07link\x1b]8;;\x07b");
    assert_eq!(visual, "alinkb");
}

#[test]
fn a_csi_sequence_is_not_visual() {
    let (all, visual) = split("\x1b[1mbold\x1b[0m");
    assert_eq!(all, "\x1b[1mbold\x1b[0m");
    assert_eq!(visual, "bold");
}

#[test]
fn control_characters_are_not_visual() {
    let (all, visual) = split("a\nb\tc");
    assert_eq!(all, "a\nb\tc");
    assert_eq!(visual, "abc");
}
