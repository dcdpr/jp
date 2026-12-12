//! Git-style inline select prompt implementation.

use std::{
    fmt::{self, Write as _},
    io,
};

use inquire::{CustomType, InquireError, ui::RenderConfig};

use crate::close::ensure_open;

/// Represents a single option in an inline select prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineOption {
    /// The character key for this option (e.g., 'y', 'n', 'q')
    pub key: char,

    /// Human-readable description of what this option does
    pub description: String,
}

impl InlineOption {
    /// Creates a new inline option with the given key and description.
    pub fn new(key: char, description: impl Into<String>) -> Self {
        Self {
            key,
            description: description.into(),
        }
    }
}

/// Git-style inline select prompt.
///
/// This provides a compact, single-line prompt where users select an option by
/// typing a single character.
/// The '?' key always shows help text.
///
/// Per-option descriptions stay behind '?'.
/// A caution the user has to see before answering belongs in
/// [`with_help_message`], which renders on the line below the prompt without
/// being asked for.
///
/// # Example
///
/// ```no_run
/// use jp_inquire::{InlineOption, InlineSelect};
///
/// let options = vec![
///     InlineOption::new('y', "proceed with the action"),
///     InlineOption::new('n', "skip this action"),
///     InlineOption::new('q', "exit without completing remaining actions"),
/// ];
///
/// let mut buf = Vec::new();
/// let handler = InlineSelect::new("Continue with this operation?", options);
/// match handler.prompt(&mut buf) {
///     Ok(ch) => println!("Selected: {ch}"),
///     Err(error) => eprintln!("Error: {error}"),
/// }
/// ```
///
/// [`with_help_message`]: Self::with_help_message
pub struct InlineSelect {
    message: String,
    options: Vec<InlineOption>,
    default: Option<char>,
    help_message: Option<String>,
}

impl InlineSelect {
    /// Creates a new inline select prompt with the given message and options.
    ///
    /// The message will be displayed before the option list, like: `{message}
    /// [y,n,q,?]?`
    ///
    /// The '?' option is automatically added to show help.
    pub fn new(message: impl Into<String>, options: Vec<InlineOption>) -> Self {
        Self {
            message: message.into(),
            options,
            default: None,
            help_message: None,
        }
    }

    /// Sets the default option.
    #[must_use]
    pub fn with_default(mut self, default: char) -> Self {
        self.default = Some(default);
        self
    }

    /// Sets a message rendered on the line below the prompt.
    ///
    /// Shown for as long as the prompt is open, without the user pressing '?',
    /// and cleared along with the prompt once an option is chosen.
    /// Use it for something the user needs in order to answer at all, such as a
    /// warning that the action cannot be reversed; the per-option descriptions
    /// remain behind '?'.
    #[must_use]
    pub fn with_help_message(mut self, help_message: impl Into<String>) -> Self {
        self.help_message = Some(help_message.into());
        self
    }

    /// Displays the prompt and waits for user input.
    ///
    /// Returns the selected option, or an error if the prompt was cancelled or
    /// another error occurred.
    ///
    /// Closed with [`close_all`] or a [`PromptCloser`] while it is open, the
    /// prompt erases its question and returns
    /// [`InquireError::OperationInterrupted`].
    /// Opened after a close request, it writes nothing and returns the same
    /// error.
    ///
    /// [`PromptCloser`]: crate::PromptCloser
    /// [`close_all`]: crate::close_all
    pub fn prompt(&self, writer: &mut dyn io::Write) -> Result<char, InquireError> {
        // Checked before the preamble below is written, as well as each time
        // the question is asked.
        ensure_open()?;

        let mut option_keys: Vec<char> = self.options.iter().map(|o| o.key).collect();
        option_keys.push('?');

        let help_text = self
            .build_help_text()
            .map_err(|e| InquireError::Custom(Box::new(e)))?;

        // `inquire`'s renderer assumes a single-line message: when it
        // redraws on submit, it clears `1 + wrapped_options_height` lines
        // and rewrites the answered prompt at that origin. A multi-line
        // message (e.g. a diff embedded in the prompt text) causes it to
        // under-count lines, leaving stray newlines and garbling output.
        // Strip off any leading body and emit it ourselves so inquire only
        // sees the final single line.
        let (body, prompt_line) = split_message(&self.message);

        if let Some(body) = body {
            writeln!(writer, "{body}")?;
        }

        let message = format!(
            "{} [{}]",
            prompt_line,
            option_keys
                .iter()
                .map(char::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );

        loop {
            let _unused = match self.ask(&message, &option_keys, &help_text, writer)? {
                '?' => writeln!(writer, "{help_text}"),
                c => return Ok(c),
            };
        }
    }

    /// Ask the question once, and return the key pressed, which may be '?'.
    ///
    /// `message` is the single line `inquire` draws, and `option_keys` are the
    /// keys it accepts.
    /// Asking again after '?' opens a new prompt, so each call returns
    /// [`InquireError::OperationInterrupted`] without drawing when a close has
    /// been requested.
    fn ask(
        &self,
        message: &str,
        option_keys: &[char],
        help_text: &str,
        writer: &mut dyn io::Write,
    ) -> Result<char, InquireError> {
        ensure_open()?;

        let handler = CustomType::<char> {
            message,
            starting_input: None,
            default: self.default,
            placeholder: None,
            help_message: self.help_message.as_deref(),
            formatter: &|c| c.to_string(),
            default_value_formatter: &|c| c.to_string(),
            parser: &|input: &str| {
                let first_char = input.trim().chars().next().ok_or(())?;
                if option_keys.contains(&first_char) {
                    return Ok(first_char);
                }

                Err(())
            },
            validators: vec![],
            error_message: format!("Invalid option:\n{help_text}"),
            render_config: RenderConfig::default(),
            submit_on_valid_parse: true,
        };

        handler.prompt_with_writer(writer)
    }

    /// Builds the help text from the options list.
    fn build_help_text(&self) -> Result<String, fmt::Error> {
        let mut buf = String::new();
        for opt in &self.options {
            writeln!(buf, "{} - {}", opt.key, opt.description)?;
        }

        write!(buf, "? - print help")?;
        Ok(buf)
    }
}

/// Splits a prompt message into an optional preamble body and the final
/// single-line prompt that gets handed to inquire.
///
/// `inquire`'s `CustomType` (the underlying primitive) tracks line counts for
/// redraw using its formatted message, which assumes a single line.
/// A multi-line message wedges its terminal-rewrite logic.
/// We split at the last newline: everything before is treated as a body to
/// print up-front, and the trailing fragment becomes the actual prompt.
fn split_message(message: &str) -> (Option<&str>, &str) {
    match message.rsplit_once('\n') {
        Some((before, last)) => (Some(before), last),
        None => (None, message),
    }
}

#[cfg(test)]
#[path = "inline_select_tests.rs"]
mod tests;
