//! Test probe for PTY tests that opens a prompt and prints its outcome.
//!
//! The first argument selects the prompt:
//!
//! - `select`: [`InlineSelect`] with two options.
//! - `select-default`: [`InlineSelect`] with a default option and help message.
//! - `reply`: [`InlineReply`].
//! - `reply-vi`: [`InlineReply`] with vi editing.
//! - `reply-hints`: the reply as [`TerminalPromptBackend`] opens it, with its
//!   hint line.
//! - `list`: the list select [`TerminalPromptBackend`] opens.
//! - `secret`: the password prompt [`TerminalPromptBackend`] opens.
//!
//! A second argument names a file.
//! When the file exists as the probe starts, the probe requests a close before
//! it opens the prompt.
//! Otherwise a background thread polls for the file to appear and requests the
//! close then, while the prompt is open.
//!
//! The close is requested with [`close_all`], or, when a third argument reads
//! `scoped`, by closing the [`PromptCloser`] the prompt is opened under.

use std::{
    env,
    io::{self, Write as _},
    path::PathBuf,
    thread,
    time::Duration,
};

use crossterm::terminal;
use jp_inquire::{
    InlineOption, InlineReply, InlineSelect, PromptCloser, ReplyEditMode, close_all, closing_on,
    prompt::{PromptBackend as _, TerminalPromptBackend},
};

const POLL_INTERVAL: Duration = Duration::from_millis(10);

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let prompt = args.next().ok_or_else(|| io::Error::other("no prompt"))?;
    let close = args.next().map(PathBuf::from);
    let scoped = args.next().as_deref() == Some("scoped");

    let closer = PromptCloser::new();
    if let Some(close) = close {
        request_close_once_present(close, scoped.then(|| closer.clone()));
    }

    let mut stdout = io::stdout();

    let outcome = closing_on(&closer, || {
        if prompt.starts_with("reply") {
            return reply(&prompt, &mut stdout);
        }

        writeln!(stdout, "above")?;
        Ok(inquire_prompt(&prompt, &mut stdout))
    })?;

    writeln!(stdout, "outcome: {outcome}")?;
    stdout.flush()
}

/// Request a close once the file at `close` exists: at once when it already
/// does, and from a background thread otherwise.
///
/// The request closes `closer` when there is one, and every prompt in the
/// process otherwise.
fn request_close_once_present(close: PathBuf, closer: Option<PromptCloser>) {
    let request = move || match &closer {
        Some(closer) => closer.close(),
        None => close_all(),
    };

    if close.exists() {
        request();
        return;
    }

    thread::spawn(move || {
        while !close.exists() {
            thread::sleep(POLL_INTERVAL);
        }
        request();
    });
}

/// Open the reply `prompt` names, in raw mode, and return its outcome as text.
fn reply(prompt: &str, stdout: &mut io::Stdout) -> io::Result<String> {
    terminal::enable_raw_mode()?;
    write!(stdout, "above\r\n")?;
    stdout.flush()?;

    let output = Box::new(io::stdout());
    let outcome = match prompt {
        "reply-hints" => TerminalPromptBackend.inline_reply(
            "Reply:",
            "",
            ReplyEditMode::Emacs,
            true,
            None,
            output,
        ),
        "reply-vi" => InlineReply::new("Reply:")
            .with_edit_mode(ReplyEditMode::Vi)
            .prompt(output),
        _ => InlineReply::new("Reply:").prompt(output),
    };

    terminal::disable_raw_mode()?;
    Ok(format!("{outcome:?}"))
}

/// Open the prompt `prompt` names, one `inquire` draws, and return its outcome
/// as text.
fn inquire_prompt(prompt: &str, stdout: &mut io::Stdout) -> String {
    match prompt {
        "list" => {
            let options = vec!["first".to_owned(), "second".to_owned()];
            let picked = TerminalPromptBackend.select("Pick one", options, None, stdout);
            format!("{picked:?}")
        }
        "secret" => {
            let secret = TerminalPromptBackend.password("Token", stdout);
            format!("{secret:?}")
        }
        _ => {
            let options = vec![
                InlineOption::new('y', "remove it"),
                InlineOption::new('n', "keep it"),
            ];
            let mut select = InlineSelect::new("Remove it?", options);
            if prompt == "select-default" {
                select = select
                    .with_default('n')
                    .with_help_message("cannot be undone");
            }

            let chosen = select.prompt(stdout);
            format!("{chosen:?}")
        }
    }
}
