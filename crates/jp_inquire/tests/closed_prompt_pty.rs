//! PTY integration tests for prompts that are asked to close.
//!
//! A prompt opened after the request returns without drawing itself.
//! A prompt `inquire` draws that is open when the request arrives returns
//! without a key being pressed, and erases the rows it drew.
#![cfg(unix)]
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::{fs, time::Duration};

use camino_tempfile::tempdir;
use jp_pty::{CommandBuilder, Screen, Size, Terminal};

const PROBE: &str = env!("CARGO_BIN_EXE_prompt_probe");
const TIMEOUT: Duration = Duration::from_secs(20);

/// The screen once the probe has opened `prompt` after a close request, and
/// exited.
fn opened_after_a_close_request(prompt: &str) -> Screen {
    let tmp = tempdir().expect("a temporary directory");
    let close = tmp.path().join("close");

    // There before the probe starts, so the probe asks for the close before it
    // opens the prompt.
    fs::write(&close, "").expect("the close file to be written");

    let terminal = Terminal::pty(Size::new(10, 80))
        .expect("a pty")
        .with_timeout(TIMEOUT);
    let mut command = CommandBuilder::new(PROBE);
    command.args([prompt, close.as_str()]);
    let mut probe = terminal.spawn(command).expect("the probe to start");

    // Nothing is typed. A prompt that opened anyway never returns, and the wait
    // times out with the prompt on the screen it reports.
    let screen = terminal
        .wait_for("the outcome", |screen| screen.contains("outcome:"))
        .expect("the prompt to return without a key being pressed");

    // `"outcome:"` appears before `main` returns. Wait for the process to exit
    // so `Child::drop` does not kill it while `atexit` flushes coverage data.
    assert_eq!(
        probe.wait_within(TIMEOUT).expect("the exit check"),
        Some(true),
        "the probe exits once its prompt has returned"
    );

    screen
}

/// The screen once the probe's `prompt` has been closed while it was open, and
/// the probe has exited.
///
/// `drawn` is text on the last row the prompt draws: the close is requested
/// once it is on screen.
/// `scoped` closes the `PromptCloser` the prompt was opened under instead of
/// every prompt in the process.
fn closed_while_open(prompt: &str, drawn: &str, scoped: bool) -> Screen {
    let tmp = tempdir().expect("a temporary directory");
    let close = tmp.path().join("close");

    let terminal = Terminal::pty(Size::new(10, 80))
        .expect("a pty")
        .with_timeout(TIMEOUT);
    let mut command = CommandBuilder::new(PROBE);
    command.args([prompt, close.as_str()]);
    if scoped {
        command.arg("scoped");
    }
    let mut probe = terminal.spawn(command).expect("the probe to start");

    terminal
        .wait_for("the prompt", |screen| screen.contains(drawn))
        .expect("the prompt to be drawn");

    fs::write(&close, "").expect("the close file to be written");

    // Nothing is typed. A prompt that does not act on the request never
    // returns, and the wait times out with the prompt on the screen it reports.
    let screen = terminal
        .wait_for("the outcome", |screen| screen.contains("outcome:"))
        .expect("the prompt to return without a key being pressed");

    assert_eq!(
        probe.wait_within(TIMEOUT).expect("the exit check"),
        Some(true),
        "the probe exits once its prompt has returned"
    );

    screen
}

#[test]
fn a_single_key_select_closed_while_open_erases_its_row() {
    let screen = closed_while_open("select", "Remove it?", false);

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_single_key_select_with_a_help_message_closed_while_open_erases_both_rows() {
    let screen = closed_while_open("select-default", "cannot be undone", false);

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_list_select_closed_while_open_erases_its_rows() {
    let screen = closed_while_open("list", "type to filter", false);

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_password_prompt_closed_while_open_erases_its_row() {
    let screen = closed_while_open("secret", "Token", false);

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

/// The tool coordinator closes a prompt this way: through the `PromptCloser`
/// the prompt was opened under, from another thread.
#[test]
fn a_select_is_closed_by_the_closer_it_was_opened_under() {
    let screen = closed_while_open("select", "Remove it?", true);

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_single_key_select_opened_after_a_close_request_is_not_shown() {
    let screen = opened_after_a_close_request("select");

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_list_select_opened_after_a_close_request_is_not_shown() {
    let screen = opened_after_a_close_request("list");

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_password_prompt_opened_after_a_close_request_is_not_shown() {
    let screen = opened_after_a_close_request("secret");

    assert_eq!(
        screen.used(),
        ["above", "outcome: Err(OperationInterrupted)"],
        "{screen}"
    );
}

#[test]
fn a_reply_opened_after_a_close_request_is_not_shown() {
    let screen = opened_after_a_close_request("reply");

    assert_eq!(
        screen.used(),
        ["above", "outcome: Ok(Cancelled)"],
        "{screen}"
    );
}
