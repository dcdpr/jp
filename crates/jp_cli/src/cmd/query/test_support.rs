//! Fixtures shared by the `jp query` tests.

use std::io;

use inquire::InquireError;
use jp_config::PartialAppConfig;
use jp_inquire::{
    InlineOption, PromptCloser, ReplyEditMode, ReplyOutcome, close_requested,
    prompt::{MockPromptBackend, PromptBackend},
};

use crate::{
    Cli,
    cli::flag::{ArgPrompts, Parsed},
    cmd::{Commands, query::Query},
};

/// Prompt backend that returns [`InquireError::OperationInterrupted`]
/// (`Ctrl+C`) for every prompt.
pub(crate) struct InterruptedPrompts;

impl PromptBackend for InterruptedPrompts {
    fn inline_select(
        &self,
        _message: &str,
        _options: Vec<InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn io::Write,
    ) -> Result<char, InquireError> {
        Err(InquireError::OperationInterrupted)
    }

    fn inline_reply(
        &self,
        _message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        _output: Box<dyn io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        Err(InquireError::OperationInterrupted)
    }

    fn select(
        &self,
        _message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn io::Write,
    ) -> Result<usize, InquireError> {
        Err(InquireError::OperationInterrupted)
    }

    fn password(
        &self,
        _message: &str,
        _writer: &mut dyn io::Write,
    ) -> Result<String, InquireError> {
        Err(InquireError::OperationInterrupted)
    }
}

/// Prompt backend that simulates closing an open inline reply (as during
/// graceful shutdown or when a tool call settles).
///
/// Menus opened before the reply consume keys from
/// [`ClosedDuringReply::after`].
/// Opening the inline reply triggers `closer.close()` and returns
/// [`ReplyOutcome::Cancelled`].
/// Any subsequent prompt returns [`InquireError::OperationInterrupted`],
/// leaving remaining keys unread.
///
/// The code under test must run inside [`jp_inquire::closing_on`] with the same
/// closer passed to [`ClosedDuringReply::after`].
pub(crate) struct ClosedDuringReply {
    menus: MockPromptBackend,
    closer: PromptCloser,
}

impl ClosedDuringReply {
    /// Answer the menus with `keys`, and close `closer` once the reply opens.
    pub(crate) fn after(keys: impl IntoIterator<Item = char>, closer: &PromptCloser) -> Self {
        Self {
            menus: MockPromptBackend::new().with_inline_responses(keys),
            closer: closer.clone(),
        }
    }
}

/// Return [`InquireError::OperationInterrupted`] if a close has been requested
/// on the current thread.
fn refuse_once_closed() -> Result<(), InquireError> {
    if close_requested() {
        return Err(InquireError::OperationInterrupted);
    }

    Ok(())
}

impl PromptBackend for ClosedDuringReply {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn io::Write,
    ) -> Result<char, InquireError> {
        refuse_once_closed()?;
        self.menus.inline_select(message, options, default, writer)
    }

    fn inline_reply(
        &self,
        _message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        _output: Box<dyn io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        self.closer.close();
        Ok(ReplyOutcome::Cancelled)
    }

    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn io::Write,
    ) -> Result<usize, InquireError> {
        refuse_once_closed()?;
        self.menus.select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn io::Write) -> Result<String, InquireError> {
        refuse_once_closed()?;
        self.menus.password(message, writer)
    }
}

/// Parse `jp query <args>` via [`Cli::try_parse_from`] without settling
/// config-dependent flags.
pub(crate) fn parsed_query(args: &[&str]) -> Result<Query<Parsed>, clap::Error> {
    let argv = ["jp", "query"].into_iter().chain(args.iter().copied());
    let Commands::Query(query) = Cli::try_parse_from(argv)?.command else {
        panic!("`jp query` parses as a query");
    };

    Ok(query)
}

/// Parse and settle `jp query <args>` against an empty config and no
/// interactive prompts.
///
/// # Panics
///
/// Panics if settling fails (for example, when `-t` names an unknown tool).
pub(crate) fn query_from(args: &[&str]) -> Result<Query, clap::Error> {
    Ok(parsed_query(args)?
        .settle(&PartialAppConfig::default(), &ArgPrompts::default())
        .expect("settles without asking"))
}

/// Parse and settle `jp query --no-edit <args>` so the editor is never opened.
pub(crate) fn parse_query(args: &[&str]) -> Result<Query, clap::Error> {
    let argv: Vec<&str> = ["--no-edit"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    query_from(&argv)
}
