use super::*;

#[test]
fn key_hints_end_with_the_keys_that_leave_the_reply() {
    assert_eq!(key_hints(ReplyEditMode::Emacs, true), [
        "Enter to send",
        "Alt+Enter for newline",
        "Ctrl+X to edit in $EDITOR",
        "Esc to go back",
        "Ctrl+C to cancel",
    ]);
}

#[test]
fn key_hints_omit_the_editor_escape_when_it_is_not_wired() {
    assert_eq!(key_hints(ReplyEditMode::Emacs, false), [
        "Enter to send",
        "Alt+Enter for newline",
        "Esc to go back",
        "Ctrl+C to cancel",
    ]);
}

#[test]
fn vi_key_hints_say_which_mode_esc_goes_back_from() {
    assert_eq!(key_hints(ReplyEditMode::Vi, true), [
        "Enter to send",
        "Alt+Enter for newline",
        "Ctrl+X to edit in $EDITOR",
        "Esc in normal mode to go back",
        "Ctrl+C to cancel",
    ]);
}

#[test]
fn hints_that_fit_are_joined() {
    let hints = ["Enter to send", "Alt+Enter for newline", "Esc to go back"];

    assert_eq!(
        fit_hints(&hints, 54),
        "Enter to send · Alt+Enter for newline · Esc to go back"
    );
}

#[test]
fn hints_that_do_not_fit_are_dropped_from_the_end() {
    let hints = ["Enter to send", "Alt+Enter for newline", "Esc to go back"];

    // One column short of all three, and exactly wide enough for two.
    assert_eq!(
        fit_hints(&hints, 53),
        "Enter to send · Alt+Enter for newline"
    );
    assert_eq!(
        fit_hints(&hints, 37),
        "Enter to send · Alt+Enter for newline"
    );
    assert_eq!(fit_hints(&hints, 36), "Enter to send");
    assert_eq!(fit_hints(&hints, 12), "");
}

#[test]
fn a_hint_after_one_that_does_not_fit_is_dropped_too() {
    // `c` alone would fit beside `a`, but the hints are in priority order: one
    // is never shown ahead of an earlier one that was dropped.
    assert_eq!(fit_hints(&["a", "too wide", "c"], 5), "a");
}

#[test]
fn hints_are_measured_in_columns() {
    // The separator's dot is two bytes wide and one column wide.
    assert_eq!(fit_hints(&["a", "b"], 5), "a · b");
}
