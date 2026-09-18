use std::{collections::VecDeque, io::Write};

use inquire::InquireError;
use parking_lot::Mutex;

use crate::{InlineOption, InlineReply, ReplyEditMode, ReplyOutcome, inline_select::InlineSelect};

/// Backend trait for interactive prompts.
///
/// This abstraction enables testing `InterruptHandler` without a real TTY.
///
/// Requires `Send + Sync` to allow use in async contexts and across threads
/// (e.g., `spawn_blocking` for tool prompts).
pub trait PromptBackend: Send + Sync {
    /// Display a single-character inline select menu (like git's `[y/n/q/?]`).
    ///
    /// Returns the selected character, or a default on error.
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError>;

    /// Display an inline reply prompt: a rich, multi-line editable buffer with
    /// a `Ctrl+X` escape to the external editor.
    ///
    /// `editor_escape` controls whether `Ctrl+X` is wired (and advertised) to
    /// open the external editor; pass `false` to present an inline-only widget.
    /// `output` is the owned stream the widget renders to (the caller's
    /// `/dev/tty` target).
    ///
    /// `help` is extra guidance for the task at hand, shown after the widget's
    /// own key hints rather than instead of them.
    /// The keys belong to the widget, so it is the widget's business to
    /// advertise them and no caller's business to remember to.
    fn inline_reply(
        &self,
        message: &str,
        initial_text: &str,
        edit_mode: ReplyEditMode,
        editor_escape: bool,
        help: Option<&str>,
        output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError>;

    /// Display a single-line text input prompt.
    fn text(
        &self,
        message: &str,
        default: Option<&str>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError>;

    /// Display a selection menu.
    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError>;

    /// Display a single-line no-echo input prompt for a secret value.
    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError>;
}

/// Blanket impl for references, enabling `&dyn PromptBackend` to work.
impl<P: PromptBackend + ?Sized> PromptBackend for &P {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        (*self).inline_select(message, options, default, writer)
    }

    fn inline_reply(
        &self,
        message: &str,
        initial_text: &str,
        edit_mode: ReplyEditMode,
        editor_escape: bool,
        help: Option<&str>,
        output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        (*self).inline_reply(
            message,
            initial_text,
            edit_mode,
            editor_escape,
            help,
            output,
        )
    }

    fn text(
        &self,
        message: &str,
        default: Option<&str>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        (*self).text(message, default, writer)
    }

    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        (*self).select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        (*self).password(message, writer)
    }
}

/// Terminal prompt backend using `jp_inquire` and `inquire`.
#[derive(Debug, Default, Clone, Copy)]
pub struct TerminalPromptBackend;

impl PromptBackend for TerminalPromptBackend {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        let mut prompt = InlineSelect::new(message, options);
        if let Some(c) = default {
            prompt = prompt.with_default(c);
        }
        prompt.prompt(writer)
    }

    fn inline_reply(
        &self,
        message: &str,
        initial_text: &str,
        edit_mode: ReplyEditMode,
        editor_escape: bool,
        help: Option<&str>,
        output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        let keys = if editor_escape {
            "Enter to send · Alt+Enter for newline · Ctrl+X to edit in $EDITOR"
        } else {
            "Enter to send · Alt+Enter for newline"
        };

        // The caller's guidance first, since it says what to write; the keys
        // after, since they say how. Appended rather than substituted: a caller
        // with something to add must not silently cost the reader the only
        // description of the keys the widget responds to.
        let help = match help {
            Some(extra) => format!("{extra} · {keys}"),
            None => keys.to_owned(),
        };

        InlineReply::new(message)
            .with_initial_text(initial_text)
            .with_edit_mode(edit_mode)
            .with_editor_escape(editor_escape)
            .with_help_message(help)
            .prompt(output)
    }

    fn text(
        &self,
        message: &str,
        default: Option<&str>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        let mut prompt = inquire::Text::new(message);
        if let Some(s) = default {
            prompt = prompt.with_default(s);
        }
        prompt.prompt_with_writer(writer)
    }

    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        let mut prompt = inquire::Select::new(message, options);
        if let Some(idx) = default {
            prompt = prompt.with_starting_cursor(idx);
        }
        prompt.prompt_with_writer(writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        inquire::Password::new(message)
            .without_confirmation()
            .prompt_with_writer(writer)
    }
}

/// Mock prompt backend for testing.
///
/// Pre-load the responses returned by the prompt methods (`inline_select`,
/// `inline_reply`, `text`, `select`).
///
/// Uses `Mutex` instead of `RefCell` to satisfy `Send + Sync` bounds.
#[derive(Debug, Default)]
pub struct MockPromptBackend {
    inline_responses: Mutex<VecDeque<char>>,
    reply_outcomes: Mutex<VecDeque<ReplyOutcome>>,
    reply_echo: Mutex<Option<String>>,
    text_responses: Mutex<VecDeque<String>>,
    select_responses: Mutex<VecDeque<String>>,
    password_responses: Mutex<VecDeque<String>>,
}

impl MockPromptBackend {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_inline_responses(self, responses: impl IntoIterator<Item = char>) -> Self {
        *self.inline_responses.lock() = responses.into_iter().collect();
        self
    }

    /// Script the outcomes returned by `inline_reply`, in order.
    ///
    /// Lets a test drive a whole reply flow, including editor escapes, e.g.
    /// `[ReplyOutcome::OpenEditor { .. },
    /// ReplyOutcome::Submit("done".into())]`.
    #[must_use]
    pub fn with_reply_outcomes(self, outcomes: impl IntoIterator<Item = ReplyOutcome>) -> Self {
        *self.reply_outcomes.lock() = outcomes.into_iter().collect();
        self
    }

    /// Render `text` to the output stream `inline_reply` is handed, before it
    /// returns its scripted outcome.
    ///
    /// The real widget draws to that stream; a mock that never writes to it
    /// leaves any decorator wrapped around it unobservable.
    #[must_use]
    pub fn with_reply_echo(self, text: impl Into<String>) -> Self {
        *self.reply_echo.lock() = Some(text.into());
        self
    }

    /// Add responses to the inline select menu.
    #[must_use]
    pub fn with_text_responses(
        self,
        responses: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        *self.text_responses.lock() = responses.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn with_select_responses(
        self,
        responses: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        *self.select_responses.lock() = responses.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn with_password_responses(
        self,
        responses: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        *self.password_responses.lock() = responses.into_iter().map(Into::into).collect();
        self
    }
}

impl PromptBackend for MockPromptBackend {
    fn inline_select(
        &self,
        _message: &str,
        _options: Vec<InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        self.inline_responses
            .lock()
            .pop_front()
            .ok_or(InquireError::OperationCanceled)
    }

    fn inline_reply(
        &self,
        _message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        mut output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        if let Some(echo) = self.reply_echo.lock().as_deref() {
            let _err = output.write_all(echo.as_bytes());
        }

        self.reply_outcomes
            .lock()
            .pop_front()
            .ok_or(InquireError::OperationCanceled)
    }

    fn text(
        &self,
        _message: &str,
        _default: Option<&str>,
        _writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        self.text_responses
            .lock()
            .pop_front()
            .ok_or(InquireError::OperationCanceled)
    }

    fn select(
        &self,
        _message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn Write,
    ) -> Result<String, InquireError> {
        self.select_responses
            .lock()
            .pop_front()
            .ok_or(InquireError::OperationCanceled)
    }

    fn password(&self, _message: &str, _writer: &mut dyn Write) -> Result<String, InquireError> {
        self.password_responses
            .lock()
            .pop_front()
            .ok_or(InquireError::OperationCanceled)
    }
}
