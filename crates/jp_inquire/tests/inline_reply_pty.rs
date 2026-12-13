//! The inline reply widget, drawing a seeded buffer into a real terminal.
//!
//! The probe seeds the buffer with a cursor-up, a line erase, and a window
//! title.
//! Painted as they are, the first two wipe the row above the prompt.
//!
//! Unix only: the test answers reedline's cursor-position query by typing the
//! reply, and on Windows reedline asks the console instead, so the typed reply
//! would land in the buffer.
#![cfg(unix)]
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::{fs, time::Duration};

use camino_tempfile::tempdir;
use jp_pty::{Child, CommandBuilder, Screen, Size, Terminal};

/// The probe binary, built by cargo alongside this test.
const PROBE: &str = env!("CARGO_BIN_EXE_inline_reply_probe");

/// The probe that opens a reply and closes it when told to.
const CLOSING_PROBE: &str = env!("CARGO_BIN_EXE_prompt_probe");

/// How long a step waits on the child.
///
/// Longer than the harness default: this waits on process startup under
/// whatever else CI is running at the time.
const TIMEOUT: Duration = Duration::from_secs(20);

#[test]
fn a_seeded_buffer_is_shown_without_redrawing_the_screen() {
    let terminal = Terminal::pty(Size::new(10, 80))
        .expect("a pty")
        .with_timeout(TIMEOUT);
    let mut probe = terminal
        .spawn(CommandBuilder::new(PROBE))
        .expect("the probe to start");

    terminal
        .wait_for("the probe's rows", |screen| screen.row(1) == "above two")
        .expect("the probe to print its rows");

    // A terminal answers reedline's question about where the cursor is; this
    // one leaves that to the test. The probe printed two rows, so the cursor is
    // at the start of the third.
    terminal.send("\x1b[3;1R").expect("the answer to be typed");

    let screen = terminal
        .wait_for("the prompt", |screen| screen.contains(" end"))
        .expect("the prompt to be drawn");

    assert_eq!(
        screen.used(),
        [
            "above one",
            "above two",
            "Edit: result ?[1A?[2Kmid?]0;pwned? end"
        ],
        "{screen}"
    );

    terminal.send("\r").expect("Enter to be typed");

    let screen = terminal
        .wait_for("the outcome", |screen| screen.contains("outcome:"))
        .expect("the reply to be submitted");

    // The reply is the text the buffer was seeded with, escape sequences and
    // all: only what the widget showed was changed.
    assert_eq!(
        screen.row(3),
        r#"outcome: Submit("result \u{1b}[1A\u{1b}[2Kmid\u{1b}]0;pwned\u{7} end")"#,
        "{screen}"
    );

    // `"outcome:"` appears before `main` returns. Wait for the process to exit
    // so `Child::drop` does not kill it while `atexit` flushes coverage data.
    assert_eq!(
        probe.wait_within(TIMEOUT).expect("the exit check"),
        Some(true),
        "the probe exits successfully once the reply is submitted"
    );
}

#[test]
fn a_closed_reply_returns_without_being_submitted() {
    let tmp = tempdir().expect("a temporary directory");
    let close = tmp.path().join("close");

    let terminal = Terminal::pty(Size::new(10, 80))
        .expect("a pty")
        .with_timeout(TIMEOUT);
    let mut command = CommandBuilder::new(CLOSING_PROBE);
    command.args(["reply", close.as_str()]);
    let mut probe = terminal.spawn(command).expect("the probe to start");

    terminal
        .wait_for("the probe's row", |screen| screen.row(0) == "above")
        .expect("the probe to print its row");

    // The probe printed one row, so the cursor is at the start of the second.
    terminal.send("\x1b[2;1R").expect("the answer to be typed");
    terminal
        .wait_for("the prompt", |screen| screen.contains("Reply:"))
        .expect("the prompt to be drawn");

    terminal.send("half a").expect("the reply to be typed");
    terminal
        .wait_for("the typed reply", |screen| screen.contains("half a"))
        .expect("the reply to be drawn");

    fs::write(&close, "").expect("the close file to be written");

    let screen = terminal
        .wait_for("the outcome", |screen| screen.contains("outcome:"))
        .expect("the reply to return");

    assert_eq!(
        screen.used(),
        ["above", "Reply: half a", "outcome: Ok(Cancelled)"],
        "{screen}"
    );

    assert_eq!(
        probe.wait_within(TIMEOUT).expect("the exit check"),
        Some(true),
        "the probe exits once its reply has returned"
    );
}

/// Spawn the probe for `prompt` in a PTY of width `columns` and wait for it to
/// render.
fn open_reply(prompt: &str, columns: u16) -> (Terminal, Child) {
    let terminal = Terminal::pty(Size::new(10, columns))
        .expect("a pty")
        .with_timeout(TIMEOUT);
    let mut command = CommandBuilder::new(CLOSING_PROBE);
    command.arg(prompt);
    let probe = terminal.spawn(command).expect("the probe to start");

    terminal
        .wait_for("the probe's row", |screen| screen.row(0) == "above")
        .expect("the probe to print its row");

    // The probe printed one row, so the cursor is at the start of the second.
    terminal.send("\x1b[2;1R").expect("the answer to be typed");
    terminal
        .wait_for("the prompt", |screen| screen.contains("Reply:"))
        .expect("the prompt to be drawn");

    (terminal, probe)
}

/// Open the probe's `prompt` reply and type `half a` into it.
fn half_typed_reply(prompt: &str) -> (Terminal, Child) {
    let (terminal, probe) = open_reply(prompt, 80);

    terminal.send("half a").expect("the reply to be typed");
    terminal
        .wait_for("the typed reply", |screen| screen.cursor() == (1, 13))
        .expect("the reply to be drawn");

    (terminal, probe)
}

/// Wait for the probe to print the reply outcome and exit, returning the final
/// screen.
fn outcome(terminal: &Terminal, mut probe: Child) -> Screen {
    let screen = terminal
        .wait_for("the outcome", |screen| screen.contains("outcome:"))
        .expect("the reply to return");

    assert_eq!(
        probe.wait_within(TIMEOUT).expect("the exit check"),
        Some(true),
        "the probe exits once its reply has returned"
    );

    screen
}

#[test]
fn a_wide_terminal_shows_every_key_on_the_hint_line() {
    let (terminal, probe) = open_reply("reply-hints", 120);

    let screen = terminal
        .wait_for("the hint line", |screen| screen.contains("Enter to send"))
        .expect("the hint line to be drawn");
    assert_eq!(
        screen.used(),
        [
            "above",
            "Reply:             Enter to send · Alt+Enter for newline · Ctrl+X to edit in $EDITOR \
             · Esc to go back · Ctrl+C to cancel"
        ],
        "{screen}"
    );

    terminal.send("\x03").expect("Ctrl-C to be typed");
    outcome(&terminal, probe);
}

#[test]
fn a_narrow_terminal_shows_the_keys_that_fit_on_the_hint_line() {
    // Reedline draws the hint line only when all of it fits beside the input.
    // All five hints take 101 columns, so in 80 the trailing ones are dropped
    // rather than the whole line.
    let (terminal, probe) = open_reply("reply-hints", 80);

    let screen = terminal
        .wait_for("the hint line", |screen| screen.contains("Enter to send"))
        .expect("the hint line to be drawn");
    assert_eq!(
        screen.used(),
        [
            "above",
            "Reply:         Enter to send · Alt+Enter for newline · Ctrl+X to edit in $EDITOR"
        ],
        "{screen}"
    );

    terminal.send("\x03").expect("Ctrl-C to be typed");
    outcome(&terminal, probe);
}

#[test]
fn escape_backs_out_of_the_reply_with_its_text() {
    let (terminal, probe) = half_typed_reply("reply");

    terminal.send("\x1b").expect("Esc to be typed");
    let screen = outcome(&terminal, probe);

    assert_eq!(
        screen.used(),
        [
            "above",
            "Reply: half a",
            r#"outcome: Ok(Back { current_text: "half a" })"#
        ],
        "{screen}"
    );
}

#[test]
fn ctrl_c_cancels_the_reply_without_its_text() {
    let (terminal, probe) = half_typed_reply("reply");

    terminal.send("\x03").expect("Ctrl-C to be typed");
    let screen = outcome(&terminal, probe);

    assert_eq!(
        screen.used(),
        ["above", "Reply: half a", "outcome: Ok(Cancelled)"],
        "{screen}"
    );
}

#[test]
fn escape_in_vi_mode_backs_out_from_normal_mode() {
    let (terminal, probe) = half_typed_reply("reply-vi");

    // The first `Esc` leaves insert mode. Normal mode places the cursor on the
    // last character rather than after it, which is the visible sign of the
    // mode switch.
    terminal.send("\x1b").expect("Esc to be typed");
    let screen = terminal
        .wait_for("normal mode", |screen| screen.cursor() == (1, 12))
        .expect("the first Esc to switch to normal mode");
    assert_eq!(screen.used(), ["above", "Reply: half a"], "{screen}");

    terminal.send("\x1b").expect("Esc to be typed");
    let screen = outcome(&terminal, probe);

    assert_eq!(
        screen.used(),
        [
            "above",
            "Reply: half a",
            r#"outcome: Ok(Back { current_text: "half a" })"#
        ],
        "{screen}"
    );
}
