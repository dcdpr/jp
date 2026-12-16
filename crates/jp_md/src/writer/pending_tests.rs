use super::*;

#[test]
fn take_splices_the_escapes_into_the_text_and_empties_the_line() {
    let mut line = PendingLine::default();
    line.push_escape("\x1b[1m".to_owned());
    line.push_str("ab");
    line.append("cd", vec![(1, "\x1b[22m".to_owned())]);

    assert_eq!(line.take(), "\x1b[1mabc\x1b[22md");
    assert!(line.is_empty());
    assert!(!line.can_wrap());
}

#[test]
fn wrap_splits_the_escapes_at_the_space() {
    let mut line = PendingLine::default();
    line.push_escape("\x1b[1m\x1b[4m".to_owned());
    line.push_str("aa");
    line.push_escape("\x1b]8;;https://e.example\x07".to_owned());
    line.mark_breakable();
    line.push_str(" b");
    line.push_escape("\x1b[22m".to_owned());
    line.push_str("c");

    let wrap = line.wrap();

    // The link starts at the space, so it is open at the break and stays with
    // the head; the bold ends after the space, so it moves to the tail.
    assert_eq!(wrap.head, "\x1b[1m\x1b[4maa\x1b]8;;https://e.example\x07");
    assert_eq!(wrap.attrs.restore_sequence(), "\x1b[1m\x1b[4m");
    assert_eq!(wrap.link.as_deref(), Some("\x1b]8;;https://e.example\x07"));
    assert_eq!(wrap.tail, "bc");
    assert_eq!(wrap.tail_escapes, vec![(1, "\x1b[22m".to_owned())]);
    assert!(line.is_empty());
    assert!(!line.can_wrap());
}
