//! Interrupt handling for the query stream pipeline.
//!
//! When the user presses Ctrl+C during a query, the `InterruptHandler` presents
//! a context-aware menu based on the current state (streaming vs tool
//! execution).
//!
//! The handler returns an [`InterruptAction`] that the caller can use to
//! determine the next step.
//!
//! ## Replies
//!
//! Choosing to reply (`r` while streaming or while tools run) opens the inline
//! reply widget ([`jp_inquire::InlineReply`]), which renders to the caller's
//! `/dev/tty` writer and offers a `Ctrl+X` escape to the configured external
//! editor.
//! Setting `interrupt.{streaming,tool_call}.compose_in_editor` skips the inline
//! step and opens the editor directly.
//!
//! ## Backing out
//!
//! `Esc` backs out one level and never ends work: on a menu it continues, and
//! in the reply widget it returns to the menu (or to the interrupted work when
//! no menu was shown), keeping the typed text as the conversation's query
//! draft.
//! `Ctrl+C` escalates on a menu, and in the reply widget returns to the menu
//! without keeping the text.
//!
//! ## Testing
//!
//! The handler uses dependency injection via [`PromptBackend`] to enable
//! testing without a real TTY.
//! In production, [`TerminalPromptBackend`] uses [`jp_inquire`].
//! In tests, [`MockPromptBackend`] provides pre-programmed responses.
//!
//! [`MockPromptBackend`]: jp_inquire::prompt::MockPromptBackend
//! [`TerminalPromptBackend`]: jp_inquire::prompt::TerminalPromptBackend

use std::sync::Arc;

use inquire::InquireError;
use jp_config::{
    editor::InlineEditMode,
    interrupt::{
        ComposeInEditor, StreamingInterruptAction, StreamingInterruptConfig, ToolInterruptAction,
        ToolInterruptConfig,
    },
};
use jp_editor::{EditOutcome, EditorBackend, EditorError};
use jp_inquire::{
    InlineOption, ReplyEditMode, ReplyOutcome,
    prompt::{PromptBackend, TerminalPromptBackend},
};
use jp_printer::Printer;
use tracing::{debug, info, warn};

use crate::{
    cmd::query::draft::{DraftSave, ReplyDraft},
    editor::{QUERY_FILENAME, report_editor_failure},
};

/// Map the configured inline edit mode onto the reply widget's edit mode.
pub(crate) fn reply_edit_mode(mode: InlineEditMode) -> ReplyEditMode {
    match mode {
        InlineEditMode::Emacs => ReplyEditMode::Emacs,
        InlineEditMode::Vi => ReplyEditMode::Vi,
    }
}

/// Why an interrupt prompt returned without a selection.
enum PromptExit {
    /// The user pressed `Esc` on the prompt, closing it.
    Dismissed,

    /// The user pressed `Ctrl+C` on the prompt, asking to get past it.
    Interrupted,

    /// The prompt could not be rendered or read at all.
    Unavailable,
}

/// Classify and record a prompt that returned without a selection.
///
/// The distinction decides whether the press escalates.
/// `Esc` closes the prompt and nothing more, so it does not.
/// `Ctrl+C` is the user asking out, so it does.
/// A prompt that could not run answered nothing, so escalating on it would end
/// the run on a decision the user never made; the press stays on the router's
/// escalation ladder instead, and a second one gets them out through the ladder
/// rather than through this prompt.
fn classify_prompt_exit(prompt: &str, error: &InquireError) -> PromptExit {
    match error {
        InquireError::OperationCanceled => {
            debug!(prompt, %error, "Interrupt prompt dismissed.");
            PromptExit::Dismissed
        }
        InquireError::OperationInterrupted => {
            debug!(prompt, %error, "Interrupt prompt interrupted.");
            PromptExit::Interrupted
        }
        _ => {
            warn!(prompt, %error, "Interrupt prompt unavailable.");
            PromptExit::Unavailable
        }
    }
}

/// Actions that can be taken after an interrupt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptAction {
    /// Stop generation gracefully.
    Stop,

    /// Abort generation, without saving the current cycle.
    Abort,

    /// Stop generation and immediately reply with a new user message.
    Reply {
        /// The reply text.
        content: String,

        /// Whether the caller has to render the reply to the terminal.
        ///
        /// `false` when the text is already on the terminal because that is
        /// where it was typed — an inline-composed reply sits in scrollback on
        /// the widget's own line, and rendering it again would double it.
        /// `true` for a reply the terminal never saw: composed in the external
        /// editor, or sent by a client somewhere else entirely.
        echo: bool,
    },

    /// Resume generation (if stream is alive) or wait (if tool is running).
    Resume,

    /// Continue generation from partial assistant content.
    ///
    /// When the stream has died (e.g., due to timeout), the partial response is
    /// committed to the Conversation before a new Provider request is built.
    /// Each Provider must encode that continuation in a form accepted by the
    /// target model; native assistant prefill is not assumed.
    Continue,

    /// Cancel all running tools and restart the entire batch.
    RestartTool,

    /// Cancel all running tools and return a response to the LLM in place of
    /// each cancelled tool's result.
    ToolCancelled {
        /// The user-supplied response.
        ///
        /// `None` when the user didn't type a message; each cancelled tool then
        /// answers with its configured `cancellation_response`.
        response: Option<String>,

        /// Whether to end the turn after recording the cancelled responses,
        /// instead of sending them back to the assistant in a follow-up
        /// request.
        exit: bool,
    },

    /// Begin a graceful shutdown.
    ///
    /// Produced when an interrupt menu itself is cancelled with Ctrl-C:
    /// pressing Ctrl-C on the menu escalates past it.
    /// `Esc` on the menu continues instead.
    /// The streaming path commits partial content before completing; the tool
    /// path cancels the running tools.
    Escalate,

    /// The menu could not be shown or read, so nothing was decided.
    ///
    /// The caller leaves the work as it was and leaves the press on the signal
    /// router's escalation ladder, so a second press gets the user out through
    /// the router instead of relying on this menu.
    PromptFailed,
}

/// Outcome of collecting a reply from the user.
enum ReplyResult {
    /// The user submitted a non-empty reply.
    /// `from_editor` records the composing surface: `true` when the text came
    /// straight from the external editor (never rendered on the terminal),
    /// `false` when it was submitted from the inline widget (visible in
    /// scrollback).
    Reply { text: String, from_editor: bool },

    /// The user submitted an empty (or whitespace-only) reply: "send nothing".
    /// The call site commits forward (the canned tool message, or back to a
    /// streaming menu that has no separate nothing-to-send action).
    Empty,

    /// The user pressed `Ctrl+C` (or the prompt errored): "back up a level".
    /// The call site returns to the interrupt menu where one exists, and
    /// otherwise falls back like `Empty`.
    ///
    /// A reply closed by a graceful shutdown reports this too.
    /// The menu the call site returns to then fails without opening, as it does
    /// for `Ctrl+C` on the menu, which escalates.
    Cancelled,

    /// The user pressed `Esc`: "back up a level", with the typed text kept as
    /// the query draft.
    /// The call site returns to the interrupt menu where one exists, and
    /// otherwise to the interrupted work.
    Back,
}

/// Handles user interrupts (Ctrl+C) during query execution.
///
/// This handler presents interactive menus and returns the user's chosen
/// action.
/// The actual handling of the action is done by the caller.
///
/// Uses [`PromptBackend`] for dependency injection, enabling testing without a
/// TTY.
pub struct InterruptHandler<P: PromptBackend = TerminalPromptBackend> {
    /// Backend that renders the menu and the inline reply prompt.
    backend: P,

    /// The configured editor, used for the `Ctrl+X` escape and the
    /// `compose_in_editor` opt-in.
    /// `None` when no editor is configured; the inline widget still works.
    editor: Option<Arc<dyn EditorBackend>>,

    /// The inline reply buffer's editing style.
    edit_mode: ReplyEditMode,

    /// Where a reply the user backs out of with `Esc` is kept.
    draft: ReplyDraft,
}

impl Default for InterruptHandler<TerminalPromptBackend> {
    fn default() -> Self {
        Self::with_backend(TerminalPromptBackend, None, ReplyEditMode::Emacs)
    }
}

impl<P: PromptBackend> InterruptHandler<P> {
    /// Create an interrupt handler with a custom prompt backend, an optional
    /// editor (for the reply escape hatch), and the inline edit mode.
    pub fn with_backend(
        backend: P,
        editor: Option<Arc<dyn EditorBackend>>,
        edit_mode: ReplyEditMode,
    ) -> Self {
        Self {
            backend,
            editor,
            edit_mode,
            draft: ReplyDraft::none(),
        }
    }

    /// Keep a reply the user backs out of with `Esc` in `draft`.
    #[must_use]
    pub fn with_reply_draft(mut self, draft: ReplyDraft) -> Self {
        self.draft = draft;
        self
    }

    /// Handle an interrupt during LLM streaming.
    ///
    /// When `config.action` is `prompt` the interrupt menu is shown; otherwise
    /// the configured action runs directly without a menu.
    /// Choosing `reply` collects a reply; backing out of a menu-driven reply
    /// returns to the menu, while a configured (menu-less) `reply` resumes.
    /// Closing the menu itself with `Esc` continues, the same as `c`.
    /// Cancelling it with `Ctrl+C` escalates: the caller should commit partial
    /// content and begin a graceful shutdown.
    /// A menu that cannot be shown at all yields
    /// [`InterruptAction::PromptFailed`] rather than an escalation, leaving the
    /// press on the router's escalation ladder.
    pub fn handle_streaming_interrupt(
        &self,
        config: &StreamingInterruptConfig,
        printer: &Printer,
        stream_alive: bool,
    ) -> InterruptAction {
        let menu = config.action == StreamingInterruptAction::Prompt;
        debug!(
            action = ?config.action,
            menu,
            stream_alive,
            "Handling streaming interrupt."
        );

        loop {
            let choice = match config.action {
                StreamingInterruptAction::Prompt => {
                    let options = vec![
                        InlineOption::new('c', "Continue"),
                        InlineOption::new('r', "Reply (stop & respond)"),
                        InlineOption::new('s', "Stop (save & exit)"),
                        InlineOption::new('a', "Abort (discard & exit)"),
                    ];

                    match self.menu_choice("streaming_menu", options, printer) {
                        Ok(choice) => choice,
                        Err(action) => return action,
                    }
                }
                StreamingInterruptAction::Continue => 'c',
                StreamingInterruptAction::Reply => 'r',
                StreamingInterruptAction::Stop => 's',
                StreamingInterruptAction::Abort => 'a',
            };

            match choice {
                'c' if stream_alive => return InterruptAction::Resume,
                'c' => return InterruptAction::Continue,
                's' => return InterruptAction::Stop,
                'a' => return InterruptAction::Abort,
                'r' => match self.collect_reply("Reply:", config.compose_in_editor, printer) {
                    ReplyResult::Reply { text, from_editor } => {
                        return InterruptAction::Reply {
                            content: text,
                            // The editor took over the screen and gave it back:
                            // whatever was composed there was never rendered
                            // here.
                            echo: from_editor,
                        };
                    }
                    // Empty submit, `Ctrl+C`, or `Esc` in a menu-driven reply
                    // re-shows the menu (the loop iterates).
                    ReplyResult::Empty | ReplyResult::Cancelled | ReplyResult::Back if menu => {}
                    // A configured (menu-less) reply has no menu to return to,
                    // so it mirrors the `'c'` branch: keep polling a live
                    // stream, otherwise continue from the partial response.
                    ReplyResult::Empty | ReplyResult::Cancelled | ReplyResult::Back
                        if stream_alive =>
                    {
                        return InterruptAction::Resume;
                    }
                    ReplyResult::Empty | ReplyResult::Cancelled | ReplyResult::Back => {
                        return InterruptAction::Continue;
                    }
                },
                _ => unreachable!("unexpected interrupt choice"),
            }
        }
    }

    /// Handle an interrupt during tool execution.
    ///
    /// Presents a menu with options to stop & respond, stop entirely, restart,
    /// or continue waiting.
    /// Choosing "Stop & respond" collects a response: a typed message stops the
    /// tool and sends it, an empty submission stops with each tool's configured
    /// cancellation response, and `Esc` or `Ctrl+C` backs out to the menu.
    /// Choosing "Stop (cancel & exit)" cancels the tools, records their
    /// configured cancellation responses, and ends the turn.
    /// Closing the menu itself with `Esc` continues, the same as `c`.
    /// Cancelling it with `Ctrl+C` escalates: the caller should cancel the
    /// tools and begin a graceful shutdown.
    ///
    /// When `config.action` is `prompt` the interrupt menu is shown; otherwise
    /// the configured action runs directly without a menu.
    pub fn handle_tool_interrupt(
        &self,
        config: &ToolInterruptConfig,
        printer: &Printer,
    ) -> InterruptAction {
        let menu = config.action == ToolInterruptAction::Prompt;
        debug!(action = ?config.action, menu, "Handling tool interrupt.");

        loop {
            let choice = match config.action {
                ToolInterruptAction::Prompt => {
                    let options = vec![
                        InlineOption::new('c', "Continue"),
                        InlineOption::new('r', "Stop & respond"),
                        InlineOption::new('s', "Stop (cancel & exit)"),
                        InlineOption::new('t', "Restart"),
                    ];

                    match self.menu_choice("tool_menu", options, printer) {
                        Ok(choice) => choice,
                        Err(action) => return action,
                    }
                }
                ToolInterruptAction::Continue => 'c',
                ToolInterruptAction::Restart => 't',
                ToolInterruptAction::Respond => 'r',
                ToolInterruptAction::Stop => 's',
            };

            match choice {
                'c' => return InterruptAction::Resume,
                't' => return InterruptAction::RestartTool,
                's' => {
                    return InterruptAction::ToolCancelled {
                        response: None,
                        exit: true,
                    };
                }
                'r' => match self.collect_reply("Reply:", config.compose_in_editor, printer) {
                    ReplyResult::Reply { text, .. } => {
                        return InterruptAction::ToolCancelled {
                            response: Some(text),
                            exit: false,
                        };
                    }
                    // `Esc` and `Ctrl+C` back up to the menu (the loop
                    // iterates).
                    ReplyResult::Cancelled | ReplyResult::Back if menu => {}
                    // A menu-less configured `respond` has no menu to back up
                    // to. `Esc` never ends work, so the tools keep running.
                    ReplyResult::Back => return InterruptAction::Resume,
                    // An empty submission stops the tool without a custom
                    // message — each tool answers with its configured
                    // cancellation response; so does a menu-less `Ctrl+C`.
                    ReplyResult::Empty | ReplyResult::Cancelled => {
                        return InterruptAction::ToolCancelled {
                            response: None,
                            exit: false,
                        };
                    }
                },
                _ => unreachable!("unexpected interrupt choice"),
            }
        }
    }

    /// Show an interrupt menu offering `options`, and return the chosen key.
    ///
    /// `Esc` closes the menu and chooses `c`, which continues in both menus.
    /// `Ctrl+C` on the menu, and a menu that cannot run, choose nothing: the
    /// error is the action the handler returns for them.
    /// `menu` names the menu in the logs.
    fn menu_choice(
        &self,
        menu: &str,
        options: Vec<InlineOption>,
        printer: &Printer,
    ) -> Result<char, InterruptAction> {
        let selected =
            self.backend
                .inline_select("Interrupted", options, None, &mut printer.prompt_writer());

        match selected {
            Ok(choice) => Ok(choice),
            Err(error) => match classify_prompt_exit(menu, &error) {
                PromptExit::Dismissed => Ok('c'),
                // A Ctrl-C that cancels the interrupt menu is an escalation,
                // not a "continue".
                PromptExit::Interrupted => Err(InterruptAction::Escalate),
                PromptExit::Unavailable => Err(InterruptAction::PromptFailed),
            },
        }
    }

    /// Collect a reply according to the `compose_in_editor` mode.
    ///
    /// - `false` / `"never"`: collect through the inline widget (the `Ctrl+X`
    ///   editor escape is wired only for `false`).
    /// - `true` / `"always"`: open the editor seeded empty.
    ///   A non-empty save is sent; an empty or cancelled editor returns to the
    ///   menu.
    ///   When the editor can't run, `true` falls back to the inline widget and
    ///   `"always"` returns to the menu (never the inline widget).
    fn collect_reply(
        &self,
        message: &str,
        compose: ComposeInEditor,
        printer: &Printer,
    ) -> ReplyResult {
        // Inline-first modes (`false` / `"never"`).
        if !compose.starts_in_editor() {
            return self.collect_reply_inline(message, compose.editor_escape(), printer);
        }

        // Editor-first modes (`true` / `"always"`): open the editor directly.
        let Some(editor) = self.editor.as_ref() else {
            // No editor configured: nothing to open.
            return self.editor_unavailable(message, compose, printer, None);
        };

        match editor.edit_text("") {
            Ok((EditOutcome::Saved, text)) if !text.trim().is_empty() => ReplyResult::Reply {
                text,
                from_editor: true,
            },
            // Empty save or a cancelled (non-zero-exit) editor: the user bailed,
            // so return to the menu.
            Ok(_) => ReplyResult::Cancelled,
            // The editor could not run.
            Err(error) => self.editor_unavailable(message, compose, printer, Some(error)),
        }
    }

    /// Handle an editor-first mode (`true` / `"always"`) when the editor can't
    /// be used — a spawn/I/O failure or no editor configured.
    ///
    /// `true` falls back to the inline widget so the user can still reply;
    /// `"always"` returns to the menu, never the inline widget (the user opted
    /// out of it).
    /// Either way the reason is surfaced on the chrome channel, in time for
    /// whatever the user is asked next.
    fn editor_unavailable(
        &self,
        message: &str,
        compose: ComposeInEditor,
        printer: &Printer,
        error: Option<EditorError>,
    ) -> ReplyResult {
        if compose.falls_back_to_inline() {
            if let Some(error) = error {
                report_editor_failure(printer, &error, "Continuing with the inline editor.");
            }
            return self.collect_reply_inline(message, compose.editor_escape(), printer);
        }

        // `"always"`: never the inline widget.
        match error {
            Some(error) => report_editor_failure(printer, &error, "Returning to the menu."),
            None => printer.prompt_eprintln("\n⚠ No editor configured; returning to the menu."),
        }
        ReplyResult::Cancelled
    }

    /// Collect a reply through the inline widget.
    ///
    /// The `Ctrl+X` editor escape always returns to the inline prompt — it is
    /// never a terminal action.
    /// The only exits are a submission (empty or not), `Esc`, and `Ctrl+C` (or
    /// a prompt error), handled explicitly, never swallowed.
    /// Text left in the widget on `Esc` is saved as the query draft.
    fn collect_reply_inline(
        &self,
        message: &str,
        editor_escape: bool,
        printer: &Printer,
    ) -> ReplyResult {
        let mut buffer = String::new();
        loop {
            let output = printer.owned_prompt_writer();
            match self.backend.inline_reply(
                message,
                &buffer,
                self.edit_mode,
                editor_escape,
                None,
                output,
            ) {
                Ok(ReplyOutcome::OpenEditor { current_text }) => {
                    // The editor escape always returns here; whatever was typed
                    // before `Ctrl+X` is preserved.
                    buffer = current_text;
                    if let Some(editor) = self.editor.as_ref() {
                        match editor.edit_text(&buffer) {
                            // Re-seed with the editor's output, even if empty.
                            Ok((EditOutcome::Saved, edited)) => buffer = edited,
                            // Aborted editor: keep the buffer as it was.
                            Ok((EditOutcome::Cancelled, _)) => {}
                            // A spawn / I/O failure is surfaced (chrome +
                            // diagnostics); the buffer is kept.
                            Err(error) => {
                                report_editor_failure(printer, &error, "Keeping your text.");
                            }
                        }
                    }
                }
                Ok(ReplyOutcome::Submit(text)) if !text.trim().is_empty() => {
                    // Even after a `Ctrl+X` round-trip the editor's output is
                    // re-seeded here and submitted from the widget, so the
                    // final text is visible on the terminal.
                    return ReplyResult::Reply {
                        text,
                        from_editor: false,
                    };
                }
                // A blank (empty or whitespace-only) submission commits forward
                // with nothing; `Ctrl+C` or a prompt error backs up a level.
                // Whitespace counts as blank so the tool path reaches its canned
                // rejection rather than sending a blank-looking reply.
                Ok(ReplyOutcome::Submit(_)) => return ReplyResult::Empty,
                Ok(ReplyOutcome::Cancelled) => return ReplyResult::Cancelled,
                Ok(ReplyOutcome::Back { current_text }) => {
                    self.save_draft(&current_text, printer);
                    return ReplyResult::Back;
                }
                Err(error) => {
                    // Every classification backs out to the caller's menu; only
                    // the log line differs.
                    let _unused = classify_prompt_exit("inline_reply", &error);
                    return ReplyResult::Cancelled;
                }
            }
        }
    }

    /// Save a reply the user backed out of as the conversation's query draft,
    /// replacing the draft, and say so.
    ///
    /// A blank reply is not saved: there is nothing to keep, and writing it
    /// would replace a draft that holds text.
    /// A draft written elsewhere during the turn is kept, and the reply is not
    /// saved.
    fn save_draft(&self, text: &str, printer: &Printer) {
        if text.trim().is_empty() {
            return;
        }

        match self.draft.save(text) {
            Ok(DraftSave::Saved) => {
                printer.prompt_eprintln(format!("Unsent reply saved to {QUERY_FILENAME}."));
            }
            // No query draft to write to (`--no-persist`, or no user-local
            // storage), so the text is dropped, as it is on `Ctrl+C`.
            Ok(DraftSave::Unavailable) => {}
            // The reply stays on screen, in the rows the widget drew.
            Ok(DraftSave::Changed) => {
                info!("Query draft changed during the turn; the unsent reply was not saved.");
                printer.prompt_eprintln(format!(
                    "⚠ {QUERY_FILENAME} was changed elsewhere during this turn, so the unsent \
                     reply was not saved."
                ));
            }
            Err(error) => {
                warn!(%error, "Failed to save the unsent reply as the query draft.");
                printer.prompt_eprintln(format!("⚠ Couldn't save the unsent reply: {error}."));
            }
        }
    }
}

#[cfg(test)]
#[path = "handler_tests.rs"]
mod tests;
