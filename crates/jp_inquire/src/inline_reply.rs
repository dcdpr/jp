//! Inline reply widget: a rich, multi-line editable prompt for short replies.
//!
//! [`InlineReply`] is built on a patched fork of the `reedline` line editor.
//! It accepts a typed reply inline, supports multi-line input (`Shift+Enter` /
//! `Alt+Enter`), and offers a `Ctrl+X` escape hatch that asks the caller to
//! open the configured external editor.
//! `Esc` backs out of the reply and returns the current buffer
//! ([`ReplyOutcome::Back`]).
//! In vi mode, `Esc` switches from insert mode to normal mode first, and backs
//! out from normal mode.
//! `Ctrl+C` cancels the reply and discards the buffer.
//! Bracketed paste is enabled for the duration of the prompt, so pasted text
//! (including newlines) is inserted into the buffer literally instead of being
//! replayed as keystrokes, where the first newline would submit the reply.
//! The widget itself never spawns an editor; it only signals intent via
//! [`ReplyOutcome::OpenEditor`], keeping `jp_inquire` free of editor concerns.

use std::{
    borrow::Cow,
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
};

use crossterm::{cursor::SetCursorStyle, event::Event};
use inquire::InquireError;
use nu_ansi_term::{Color, Style};
use parking_lot::Mutex;
use reedline::{
    CursorConfig, EditCommand, EditMode, Emacs, Highlighter, KeyCode, KeyModifiers, Keybindings,
    Prompt, PromptEditMode, PromptHistorySearch, PromptViMode, Reedline, ReedlineEvent,
    ReedlineRawEvent, Signal, StyledText, Vi, default_emacs_keybindings,
    default_vi_insert_keybindings, default_vi_normal_keybindings,
};

use crate::{
    close::{CloseWatch, POLL_INTERVAL},
    terminal::LEAVE_WIDGET,
};

/// Number of active [`InlineReply`] prompts currently awaiting input.
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// Return `true` if an [`InlineReply`] prompt is currently active (with
/// bracketed paste and keyboard enhancement flags enabled).
pub(crate) fn is_open() -> bool {
    OPEN.load(Ordering::Acquire) > 0
}

/// Guard that increments [`OPEN`] while an [`InlineReply`] is active.
struct OpenReply;

impl OpenReply {
    fn new() -> Self {
        OPEN.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for OpenReply {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Host-command sentinel used to surface the editor-escape keybinding through
/// reedline's `ExecuteHostCommand` → [`Signal::HostCommand`] passthrough.
///
/// The leading NUL keeps it from colliding with any value a user could type.
const OPEN_EDITOR_SENTINEL: &str = "\u{0}jp:open-editor";

/// Host-command sentinel for backing out of the reply with `Esc`.
///
/// Uses a host command rather than reedline's `CtrlC` event because `CtrlC`
/// clears the buffer before returning.
const BACK_SENTINEL: &str = "\u{0}jp:back";

/// Editing style for the inline reply buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplyEditMode {
    /// Emacs-style keybindings.
    #[default]
    Emacs,

    /// Vi-style modal editing (insert/normal modes).
    Vi,
}

/// The outcome of an [`InlineReply`] prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyOutcome {
    /// The user pressed Enter.
    ///
    /// Carries the buffer, which may be empty; the meaning of an empty
    /// submission is the caller's policy.
    Submit(String),

    /// The user cancelled with `Ctrl+C`, or the prompt was closed with
    /// [`close_all`] or a [`PromptCloser`].
    ///
    /// [`PromptCloser`]: crate::PromptCloser
    /// [`close_all`]: crate::close_all
    Cancelled,

    /// The user backed out of the reply with `Esc`.
    ///
    /// Carries the current buffer (which may be empty) so the caller can
    /// preserve the unsent text.
    Back {
        /// The buffer contents at the time the user backed out.
        current_text: String,
    },

    /// The user asked to escalate to the external editor (`Ctrl+X`).
    ///
    /// Carries the current buffer so the caller can seed the editor with it.
    OpenEditor {
        /// The buffer contents at the time the editor was requested.
        current_text: String,
    },
}

/// A prompt for a short, optionally multi-line reply.
pub struct InlineReply {
    message: String,
    initial_text: String,
    help_message: Option<String>,
    edit_mode: ReplyEditMode,
    editor_escape: bool,
}

impl InlineReply {
    /// Create a reply prompt with the given message, rendered before the
    /// buffer.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            initial_text: String::new(),
            help_message: None,
            edit_mode: ReplyEditMode::default(),
            editor_escape: true,
        }
    }

    /// Seed the buffer with `text` (e.g. the output of a prior editor escape).
    #[must_use]
    pub fn with_initial_text(mut self, text: impl Into<String>) -> Self {
        self.initial_text = text.into();
        self
    }

    /// Set a help message rendered alongside the prompt (e.g. advertising the
    /// `Alt+Enter` newline fallback).
    #[must_use]
    pub fn with_help_message(mut self, msg: impl Into<String>) -> Self {
        self.help_message = Some(msg.into());
        self
    }

    /// Select the editing style of the inline buffer.
    #[must_use]
    pub fn with_edit_mode(mut self, mode: ReplyEditMode) -> Self {
        self.edit_mode = mode;
        self
    }

    /// Enable or disable the `Ctrl+X` escape to the external editor.
    ///
    /// When disabled, `Ctrl+X` is left unbound (the widget never emits
    /// [`ReplyOutcome::OpenEditor`]); the caller should also omit any editor
    /// hint from the help message.
    #[must_use]
    pub fn with_editor_escape(mut self, enabled: bool) -> Self {
        self.editor_escape = enabled;
        self
    }

    /// Display the prompt and block until the user submits, cancels, backs out,
    /// or requests the external editor, or the prompt is closed.
    ///
    /// `output` is the stream reedline renders to (the caller's `/dev/tty`
    /// writer); it is owned for the duration of the prompt.
    /// The caller drains any buffered terminal output before calling and
    /// restores it afterwards.
    ///
    /// When closed programmatically or dismissed with `Esc`, this leaves the
    /// rendered prompt rows intact and moves the cursor to the start of the
    /// line below.
    pub fn prompt(&self, output: Box<dyn Write + Send>) -> Result<ReplyOutcome, InquireError> {
        let watch = CloseWatch::current();
        if watch.requested() {
            return Ok(ReplyOutcome::Cancelled);
        }

        let mut output = SharedOutput::new(output);
        let close = Arc::new(AtomicBool::new(false));

        let mut engine = Reedline::create()
            .with_output(Box::new(output.clone()))
            .with_break_signal(Arc::clone(&close))
            .with_edit_mode(self.build_edit_mode())
            // Ask the terminal to bracket pastes so a pasted newline is
            // inserted into the buffer instead of submitting the reply.
            // Terminals that don't support bracketed paste ignore the
            // enable sequence, so this is safe unconditionally.
            .use_bracketed_paste(true)
            .use_kitty_keyboard_enhancement(true)
            .with_highlighter(Box::new(PlainBuffer));

        if self.edit_mode == ReplyEditMode::Vi {
            // Distinct cursor shapes for insert/normal, as a vi user expects.
            engine = engine.with_cursor_config(CursorConfig {
                vi_insert: Some(SetCursorStyle::BlinkingBar),
                vi_normal: Some(SetCursorStyle::SteadyBlock),
                emacs: None,
            });
        }

        if !self.initial_text.is_empty() {
            engine.run_edit_commands(&[EditCommand::InsertString(self.initial_text.clone())]);
        }

        let prompt = ReplyPrompt {
            message: self.message.clone(),
            help: self.help_message.clone().unwrap_or_default(),
        };

        let open = OpenReply::new();
        let closing = CloseSignal::raise_on(watch, close);
        let signal = engine.read_line(&prompt).map_err(InquireError::IO);
        drop(closing);
        drop(open);

        let signal = signal?;
        if leaves_cursor_in_buffer(&signal) {
            // Move to the next line and clear below the prompt.
            output.write_all(LEAVE_WIDGET.as_bytes())?;
            output.flush()?;
        }

        Ok(outcome_from_signal(
            signal,
            engine.current_buffer_contents(),
        ))
    }

    /// Build the reedline edit mode, registering JP's custom bindings into the
    /// emacs map, or into both vi keymaps (insert *and* normal) so the editor
    /// escape and newline bindings work regardless of vi mode.
    fn build_edit_mode(&self) -> Box<dyn EditMode> {
        match self.edit_mode {
            ReplyEditMode::Emacs => {
                let mut keybindings = default_emacs_keybindings();
                add_custom_bindings(&mut keybindings, self.editor_escape);
                add_back_binding(&mut keybindings);
                Box::new(Emacs::new(keybindings))
            }
            ReplyEditMode::Vi => {
                let mut insert = default_vi_insert_keybindings();
                add_custom_bindings(&mut insert, self.editor_escape);
                let mut normal = default_vi_normal_keybindings();
                add_custom_bindings(&mut normal, self.editor_escape);
                Box::new(ViReply::new(Vi::new(insert, normal)))
            }
        }
    }
}

/// Build the reedline event that backs out of the reply while preserving the
/// buffer.
fn back_event() -> ReedlineEvent {
    ReedlineEvent::ExecuteHostCommand(BACK_SENTINEL.to_owned())
}

/// Return `true` if `signal` exits reedline with the cursor still inside the
/// input buffer.
///
/// Reedline moves the cursor below the buffer for a submission and for
/// `Ctrl+C`, but not for an external break or a host command, which it expects
/// to resume from.
/// Excludes the editor escape because the caller re-opens the widget afterward.
fn leaves_cursor_in_buffer(signal: &Signal) -> bool {
    match signal {
        Signal::ExternalBreak(_) => true,
        Signal::HostCommand(command) => command == BACK_SENTINEL,
        _ => false,
    }
}

/// Reedline's vi mode, with `Esc` in normal mode backing out of the reply.
///
/// Wraps [`Vi`] instead of registering a keymap entry because [`Vi`] intercepts
/// `Esc` to switch to normal mode before consulting either keymap.
///
/// Leaves `handle_mode_specific_event` at its default because no reply binding
/// emits `ReedlineEvent::ViChangeMode`, and its return type is private to
/// reedline.
struct ViReply {
    vi: Vi,

    /// Whether a multi-key normal-mode command (such as the `d` in `dw`) may be
    /// in progress.
    ///
    /// When `true`, `Esc` cancels the pending command instead of backing out of
    /// the reply.
    /// [`Vi`] keeps its pending keys private, so this is inferred: a character
    /// key outside insert mode that produces no event either started a command
    /// or was rejected, and both count as pending.
    pending: bool,
}

impl ViReply {
    fn new(vi: Vi) -> Self {
        Self { vi, pending: false }
    }
}

impl EditMode for ViReply {
    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        let event = Event::from(event);
        let key = match &event {
            Event::Key(key) => Some((key.modifiers, key.code)),
            _ => None,
        };
        let esc = key == Some((KeyModifiers::NONE, KeyCode::Esc));
        let mode = self.vi.edit_mode();

        if esc && mode == PromptEditMode::Vi(PromptViMode::Normal) && !self.pending {
            return back_event();
        }

        // The event came out of a `ReedlineRawEvent`, so it converts back.
        let Ok(event) = ReedlineRawEvent::try_from(event) else {
            return ReedlineEvent::None;
        };
        let parsed = self.vi.parse_event(event);

        if esc {
            // `Esc` cancels any pending multi-key command.
            self.pending = false;
        } else if mode != PromptEditMode::Vi(PromptViMode::Insert)
            && matches!(key, Some((_, KeyCode::Char(_))))
        {
            self.pending = parsed == ReedlineEvent::None;
        }

        parsed
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.vi.edit_mode()
    }
}

/// Register JP's custom bindings into `keybindings`:
///
/// - `Ctrl+X` escapes to the external editor (via the host-command sentinel),
///   unless `editor_escape` is `false`.
/// - `Shift+Enter` (kitty protocol) and `Alt+Enter` (portable fallback) insert
///   a newline for multi-line input.
fn add_custom_bindings(keybindings: &mut Keybindings, editor_escape: bool) {
    if editor_escape {
        keybindings.add_binding(
            KeyModifiers::CONTROL,
            KeyCode::Char('x'),
            ReedlineEvent::ExecuteHostCommand(OPEN_EDITOR_SENTINEL.to_owned()),
        );
    }
    keybindings.add_binding(
        KeyModifiers::SHIFT,
        KeyCode::Enter,
        ReedlineEvent::Edit(vec![EditCommand::InsertNewline]),
    );
    keybindings.add_binding(
        KeyModifiers::ALT,
        KeyCode::Enter,
        ReedlineEvent::Edit(vec![EditCommand::InsertNewline]),
    );
}

/// Bind `Esc` to back out of the reply.
///
/// Applies to the emacs keymap only; in vi mode, [`ViReply`] handles `Esc`.
fn add_back_binding(keybindings: &mut Keybindings) {
    // Overrides reedline's default `Esc`, which closes a completion menu,
    // clears a text selection, and leaves a history search. `Esc` backs out of
    // the reply from those states too: reedline reports its default as handled
    // whether or not it did anything, so it cannot be chained ahead of this.
    keybindings.add_binding(KeyModifiers::NONE, KeyCode::Esc, back_event());
}

/// Map a reedline [`Signal`] to a [`ReplyOutcome`].
///
/// `buffer` is the engine's current buffer, used when the editor escape fires:
/// reedline leaves the buffer intact when `ExecuteHostCommand` exits, so the
/// caller can seed the editor with what was already typed.
fn outcome_from_signal(signal: Signal, buffer: &str) -> ReplyOutcome {
    match signal {
        Signal::HostCommand(cmd) if cmd == OPEN_EDITOR_SENTINEL => ReplyOutcome::OpenEditor {
            current_text: buffer.to_owned(),
        },
        Signal::HostCommand(cmd) if cmd == BACK_SENTINEL => ReplyOutcome::Back {
            current_text: buffer.to_owned(),
        },
        Signal::Success(text) => ReplyOutcome::Submit(text),
        // Ctrl+C / Ctrl+D, a break because the prompt was closed, any
        // non-sentinel host command, and any future (`#[non_exhaustive]`)
        // variant cancel the reply.
        _ => ReplyOutcome::Cancelled,
    }
}

/// Shared writer wrapper so [`InlineReply::prompt`] can write [`LEAVE_WIDGET`]
/// after `reedline` returns.
#[derive(Clone)]
struct SharedOutput(Arc<Mutex<Box<dyn Write + Send>>>);

impl SharedOutput {
    fn new(output: Box<dyn Write + Send>) -> Self {
        Self(Arc::new(Mutex::new(output)))
    }
}

impl Write for SharedOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().flush()
    }
}

/// Background watcher that sets reedline's break signal when [`CloseWatch`]
/// fires.
///
/// Reedline resets its break flag when handling the break, whereas
/// [`CloseWatch`] remains set, so a dedicated `AtomicBool` is bridged from a
/// polling thread.
struct CloseSignal {
    open: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl CloseSignal {
    fn raise_on(watch: CloseWatch, signal: Arc<AtomicBool>) -> Self {
        let (open, returned) = mpsc::channel::<()>();

        let thread = thread::spawn(move || {
            while returned.recv_timeout(POLL_INTERVAL) == Err(RecvTimeoutError::Timeout) {
                if watch.requested() {
                    signal.store(true, Ordering::Release);
                    return;
                }
            }
        });

        Self {
            open: Some(open),
            thread: Some(thread),
        }
    }
}

impl Drop for CloseSignal {
    fn drop(&mut self) {
        drop(self.open.take());
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

/// Paints the buffer with each control character other than a line break or a
/// tab shown as `?` in reverse video.
///
/// The buffer can be seeded with text JP did not write, such as a tool result
/// the user edits before it is sent, and reedline writes what a highlighter
/// returns to the terminal as it is: a control character there would move the
/// cursor or restyle the screen.
/// The buffer keeps the characters, so submitting it unchanged returns the text
/// it was seeded with.
///
/// A stand-in has as many bytes as the character it replaces, one `?` per byte,
/// because reedline cuts what it paints at the cursor's byte offset into the
/// buffer.
struct PlainBuffer;

impl Highlighter for PlainBuffer {
    fn highlight(&self, line: &str, _cursor: usize) -> StyledText {
        let mut styled = StyledText::new();
        let mut text_start = 0;

        for (at, c) in line.char_indices() {
            if !c.is_control() || matches!(c, '\n' | '\t') {
                continue;
            }

            if text_start < at {
                styled.push((text_style(), line[text_start..at].to_owned()));
            }
            styled.push((marker_style(), "?".repeat(c.len_utf8())));
            text_start = at + c.len_utf8();
        }

        if text_start < line.len() {
            styled.push((text_style(), line[text_start..].to_owned()));
        }

        styled
    }
}

/// How the buffer's text is painted: the color reedline gives a buffer when no
/// highlighter is set.
fn text_style() -> Style {
    Color::White.normal()
}

/// How the stand-in for a control character is painted.
fn marker_style() -> Style {
    Color::White.reverse()
}

/// Minimal reedline [`Prompt`] in JP's reply style: the message, the buffer,
/// and an optional help string on the right.
struct ReplyPrompt {
    message: String,
    help: String,
}

impl Prompt for ReplyPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.message)
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.help)
    }

    fn render_prompt_indicator(&self, _edit_mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(" ")
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed("… ")
    }

    fn render_prompt_history_search_indicator(
        &self,
        _history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
}

#[cfg(test)]
#[path = "inline_reply_tests.rs"]
mod tests;
