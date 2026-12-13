use std::{collections::VecDeque, io::Write};

use crossterm::terminal;
use inquire::InquireError;
use jp_term::width::display_width;
use parking_lot::Mutex;

use crate::{
    InlineOption, InlineReply, ReplyEditMode, ReplyOutcome, close::ensure_open,
    inline_select::InlineSelect,
};

/// Backend trait for interactive prompts.
///
/// This abstraction enables testing `InterruptHandler` without a real TTY.
///
/// Requires `Send + Sync` to allow use in async contexts and across threads
/// (e.g., tool prompts, which run on threads of their own).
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

    /// Display a selection menu, returning the index of the chosen option.
    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError>;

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

    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        (*self).select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        (*self).password(message, writer)
    }
}

/// Terminal prompt backend using `jp_inquire` and `inquire`.
///
/// Every prompt can be closed via [`close_all`] or a [`PromptCloser`].
/// A closed [`InlineReply`] returns [`ReplyOutcome::Cancelled`].
/// [`InlineSelect`], `select`, and `password` are rendered by `inquire`.
/// When closed while open, they erase their rows; when opened after a close
/// request, they write nothing.
/// In both cases they return [`InquireError::OperationInterrupted`].
///
/// [`PromptCloser`]: crate::PromptCloser
/// [`close_all`]: crate::close_all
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
        // The caller's guidance first, since it says what to write; the keys
        // after, since they say how. Appended rather than substituted: a caller
        // with something to add must not silently cost the reader the only
        // description of the keys the widget responds to.
        let mut hints: Vec<&str> = help.into_iter().collect();
        hints.extend(key_hints(edit_mode, editor_escape));

        let help = fit_hints(&hints, hint_columns(message, initial_text));

        InlineReply::new(message)
            .with_initial_text(initial_text)
            .with_edit_mode(edit_mode)
            .with_editor_escape(editor_escape)
            .with_help_message(help)
            .prompt(output)
    }

    fn select(
        &self,
        message: &str,
        options: Vec<String>,
        default: Option<usize>,
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        ensure_open()?;

        let mut prompt = inquire::Select::new(message, options);
        if let Some(idx) = default {
            prompt = prompt.with_starting_cursor(idx);
        }
        prompt
            .raw_prompt_with_writer(writer)
            .map(|choice| choice.index)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        ensure_open()?;

        inquire::Password::new(message)
            .without_confirmation()
            .prompt_with_writer(writer)
    }
}

/// Return the key hints for the inline reply widget in priority order.
///
/// Trailing hints are dropped first when the terminal is too narrow to show all
/// of them.
fn key_hints(edit_mode: ReplyEditMode, editor_escape: bool) -> Vec<&'static str> {
    let mut hints = vec!["Enter to send", "Alt+Enter for newline"];
    if editor_escape {
        hints.push("Ctrl+X to edit in $EDITOR");
    }
    hints.push(match edit_mode {
        ReplyEditMode::Emacs => "Esc to go back",
        // In insert mode `Esc` switches to normal mode.
        ReplyEditMode::Vi => "Esc in normal mode to go back",
    });
    hints.push("Ctrl+C to cancel");
    hints
}

/// Join the leading `hints` that fit in `columns`, separated by a middle dot.
///
/// Reedline draws the hint line only when all of it fits beside the input, so a
/// line that is too wide shows nothing.
/// Hints are dropped from the end until the rest fits.
fn fit_hints(hints: &[&str], columns: usize) -> String {
    let mut line = String::new();
    let mut width = 0;

    for hint in hints {
        let separator = if line.is_empty() { "" } else { " · " };
        width += display_width(separator) + display_width(hint);
        if width > columns {
            break;
        }

        line.push_str(separator);
        line.push_str(hint);
    }

    line
}

/// Return the number of terminal columns available for the hint line alongside
/// `message` and the first line of `initial_text`.
///
/// Returns `usize::MAX` when the terminal width cannot be determined.
fn hint_columns(message: &str, initial_text: &str) -> usize {
    let columns = match terminal::size() {
        Ok((columns, _rows)) if columns > 0 => usize::from(columns),
        _ => return usize::MAX,
    };

    let first_line_width = |text: &str| text.lines().next().map_or(0, display_width);

    // The prompt indicator takes a column.
    let taken = first_line_width(message) + first_line_width(initial_text) + 1;
    columns.saturating_sub(taken)
}

/// Mock prompt backend for testing.
///
/// Pre-load the responses returned by the prompt methods (`inline_select`,
/// `inline_reply`, `select`, `password`).
/// When the response queue is empty, prompts return
/// [`InquireError::OperationCanceled`] (matching `Esc`).
///
/// Uses `Mutex` instead of `RefCell` to satisfy `Send + Sync` bounds.
#[derive(Debug, Default)]
pub struct MockPromptBackend {
    inline_responses: Mutex<VecDeque<char>>,
    reply_outcomes: Mutex<VecDeque<ReplyOutcome>>,
    reply_seeds: Mutex<Vec<String>>,
    select_responses: Mutex<VecDeque<usize>>,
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

    /// The text each `inline_reply` call opened its buffer with, in call order.
    #[must_use]
    pub fn reply_seeds(&self) -> Vec<String> {
        self.reply_seeds.lock().clone()
    }

    /// Script the option indices returned by `select`, in order.
    #[must_use]
    pub fn with_select_responses(self, responses: impl IntoIterator<Item = usize>) -> Self {
        *self.select_responses.lock() = responses.into_iter().collect();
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

    /// Writes `message` to `output` before answering.
    ///
    /// The real widget draws on the stream it is handed.
    /// Left untouched, the stream would let a test assert on what a prompt
    /// renders and pass with no prompt rendered at all.
    fn inline_reply(
        &self,
        message: &str,
        initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        mut output: Box<dyn Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        write!(output, "{message}")?;
        self.reply_seeds.lock().push(initial_text.to_owned());

        self.reply_outcomes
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
    ) -> Result<usize, InquireError> {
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

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
