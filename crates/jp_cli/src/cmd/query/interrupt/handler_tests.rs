use std::{fs, sync::Arc};

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use inquire::InquireError;
use jp_editor::MockEditorBackend;
use jp_inquire::{
    InlineOption, PromptCloser, ReplyEditMode, ReplyOutcome, closing_on,
    prompt::{MockPromptBackend, PromptBackend},
};
use jp_printer::{OutputFormat, Printer};
use jp_storage::backend::FsStorageBackend;

use super::*;
use crate::{
    cmd::query::tests::test_support::{ClosedDuringReply, InterruptedPrompts},
    editor::draft_revision,
    tests::test_support::make_id,
};

fn make_printer() -> Printer {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer
}

/// Streaming config with the given action and no straight-to-editor opt-in.
fn streaming(action: StreamingInterruptAction) -> StreamingInterruptConfig {
    StreamingInterruptConfig {
        action,
        compose_in_editor: ComposeInEditor::Inline,
    }
}

/// Tool config with the given action and no straight-to-editor opt-in.
fn tool(action: ToolInterruptAction) -> ToolInterruptConfig {
    ToolInterruptConfig {
        action,
        compose_in_editor: ComposeInEditor::Inline,
    }
}

/// Build a handler with no editor configured (emacs inline editing).
fn handler(backend: MockPromptBackend) -> InterruptHandler<MockPromptBackend> {
    InterruptHandler::with_backend(backend, None, ReplyEditMode::Emacs)
}

/// Build a handler with a (mock) editor for the reply escape hatch.
fn handler_with_editor(
    backend: MockPromptBackend,
    editor: MockEditorBackend,
) -> InterruptHandler<MockPromptBackend> {
    InterruptHandler::with_backend(backend, Some(Arc::new(editor)), ReplyEditMode::Emacs)
}

/// A backend whose prompts cannot run at all, as when there is no usable
/// terminal to read from.
///
/// Distinct from an empty [`MockPromptBackend`], which reports
/// `OperationCanceled` — the user pressing `Esc` on the prompt.
struct UnavailableBackend;

impl PromptBackend for UnavailableBackend {
    fn inline_select(
        &self,
        _message: &str,
        _options: Vec<InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<char, InquireError> {
        Err(InquireError::NotTTY)
    }

    fn inline_reply(
        &self,
        _message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        _output: Box<dyn std::io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        Err(InquireError::NotTTY)
    }

    fn select(
        &self,
        _message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<usize, InquireError> {
        Err(InquireError::NotTTY)
    }

    fn password(
        &self,
        _message: &str,
        _writer: &mut dyn std::io::Write,
    ) -> Result<String, InquireError> {
        Err(InquireError::NotTTY)
    }
}

/// A menu the user cancels with `Ctrl+C` is a request to get past it, so it
/// escalates.
#[test]
fn streaming_menu_cancelled_with_ctrl_c_escalates() {
    let handler = InterruptHandler::with_backend(InterruptedPrompts, None, ReplyEditMode::Emacs);
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Escalate);
}

/// `Esc` on the menu closes it and nothing more: the stream keeps going, as it
/// does for `c`.
#[test]
fn streaming_menu_closed_with_esc_resumes_a_live_stream() {
    // An empty mock queue reports `OperationCanceled`, which is `Esc`.
    let handler = handler(MockPromptBackend::new());
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn streaming_menu_closed_with_esc_continues_from_a_dead_stream() {
    let handler = handler(MockPromptBackend::new());
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        false,
    );
    assert_eq!(action, InterruptAction::Continue);
}

/// A menu that cannot run answered nothing, so it must not escalate: doing so
/// would end the run on a decision the user never made.
/// The press stays on the router's escalation ladder, which is what gets the
/// user out on the next one.
#[test]
fn streaming_menu_that_cannot_run_does_not_escalate() {
    let handler = InterruptHandler::with_backend(UnavailableBackend, None, ReplyEditMode::Emacs);
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::PromptFailed);
}

#[test]
fn tool_menu_that_cannot_run_does_not_escalate() {
    let handler = InterruptHandler::with_backend(UnavailableBackend, None, ReplyEditMode::Emacs);
    let action = handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::PromptFailed);
}

#[test]
fn streaming_interrupt_stop() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['s']));
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn streaming_interrupt_abort() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['a']));
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Abort);
}

#[test]
fn streaming_interrupt_reply_submits() {
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("my reply message".into())]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "my reply message".into(),
        echo: false,
    });
}

#[test]
fn streaming_interrupt_reply_cancel_returns_to_menu() {
    // `r` → cancel the reply → back to the menu → `s` → Stop.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Cancelled]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn streaming_interrupt_reply_esc_returns_to_menu() {
    // `r` → `Esc` in the reply → back to the menu → `s` → Stop.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "half a reply".into(),
        }]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn streaming_interrupt_reply_empty_returns_to_menu_then_submits() {
    // `r` → empty submit → back to menu → `r` → submit "second try".
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 'r'])
        .with_reply_outcomes([
            ReplyOutcome::Submit(String::new()),
            ReplyOutcome::Submit("second try".into()),
        ]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "second try".into(),
        echo: false,
    });
}

#[test]
fn streaming_interrupt_open_editor_re_seeds_then_submits() {
    // `r` → Ctrl+X → editor returns text → re-seeded inline prompt → submit.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([
            ReplyOutcome::OpenEditor {
                current_text: "draft".into(),
            },
            ReplyOutcome::Submit("from the editor, edited inline".into()),
        ]);
    let editor = MockEditorBackend::always("from the editor");
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    // The `Ctrl+X` round-trip ends with a widget submission, so the text is on
    // the terminal and echoing it would double it.
    assert_eq!(action, InterruptAction::Reply {
        content: "from the editor, edited inline".into(),
        echo: false,
    });
}

#[test]
fn streaming_interrupt_open_editor_empty_re_prompts_then_menu() {
    // `r` → Ctrl+X → editor emptied → re-prompt inline (empty) → empty submit →
    // back to menu → `s` → Stop. The editor escape is never terminal.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([
            ReplyOutcome::OpenEditor {
                current_text: String::new(),
            },
            ReplyOutcome::Submit(String::new()),
        ]);
    let editor = MockEditorBackend::empty();
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn streaming_interrupt_continue_stream_alive() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['c']));
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn streaming_interrupt_continue_stream_dead() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['c']));
    let action = handler.handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        false,
    );
    assert_eq!(action, InterruptAction::Continue);
}

#[test]
fn tool_interrupt_stop_with_custom_response() {
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("don't run this tool".into())]);
    let action =
        handler(backend).handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: Some("don't run this tool".into()),
        exit: false
    });
}

#[test]
fn tool_interrupt_stop_empty_sends_no_custom_message() {
    // An empty reply cancels without a custom message; each tool then answers
    // with its configured cancellation response.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit(String::new())]);
    let action =
        handler(backend).handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: None,
        exit: false
    });
}

#[test]
fn tool_interrupt_reply_cancel_returns_to_menu() {
    // `Ctrl+C` in the reply prompt backs out to the tool menu (it does NOT send
    // the canned message); a follow-up `c` then continues.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 'c'])
        .with_reply_outcomes([ReplyOutcome::Cancelled]);
    let action =
        handler(backend).handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn tool_interrupt_reply_esc_returns_to_menu() {
    // `Esc` in the reply prompt backs out to the tool menu, where `t` then
    // restarts. Without the menu coming back the `t` would go unread.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 't'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "half a reply".into(),
        }]);
    let action =
        handler(backend).handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::RestartTool);
}

#[test]
fn tool_interrupt_stop_whitespace_sends_no_custom_message() {
    // A whitespace-only reply is treated as blank and cancels without a
    // custom message, rather than sending a blank-looking tool response.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("   \n\t ".into())]);
    let action =
        handler(backend).handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: None,
        exit: false
    });
}

#[test]
fn tool_interrupt_stop_exits_turn() {
    // The `s` menu entry cancels the tools and ends the turn: no reply is
    // collected, and `exit` is set.
    let handler = handler(MockPromptBackend::new().with_inline_responses(['s']));
    let action = handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: None,
        exit: true
    });
}

#[test]
fn tool_interrupt_restart() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['t']));
    let action = handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::RestartTool);
}

#[test]
fn tool_interrupt_continue() {
    let handler = handler(MockPromptBackend::new().with_inline_responses(['c']));
    let action = handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::Resume);
}

// A configured (non-prompt) action runs without consulting the prompt backend:
// the empty backend would error if the menu were shown.

#[test]
fn configured_streaming_stop_skips_menu() {
    let action = handler(MockPromptBackend::new()).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Stop),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn configured_streaming_abort_skips_menu() {
    let action = handler(MockPromptBackend::new()).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Abort),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Abort);
}

#[test]
fn configured_streaming_continue_tracks_stream_liveness() {
    let alive = handler(MockPromptBackend::new()).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Continue),
        &make_printer(),
        true,
    );
    assert_eq!(alive, InterruptAction::Resume);

    let dead = handler(MockPromptBackend::new()).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Continue),
        &make_printer(),
        false,
    );
    assert_eq!(dead, InterruptAction::Continue);
}

#[test]
fn configured_streaming_reply_uses_inline_prompt() {
    // A menu-less `reply` collects through the inline widget; backing out
    // resumes rather than returning to a (non-existent) menu.
    let backend = MockPromptBackend::new()
        .with_reply_outcomes([ReplyOutcome::Submit("changed my mind".into())]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Reply),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "changed my mind".into(),
        echo: false,
    });
}

#[test]
fn configured_streaming_reply_cancel_resumes() {
    let backend = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Reply),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn configured_streaming_reply_esc_resumes() {
    let backend = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Back {
        current_text: "half a reply".into(),
    }]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Reply),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn configured_streaming_reply_cancel_continues_when_stream_dead() {
    // A menu-less `reply` that backs out has no menu to return to. With the
    // stream already finished it must continue from the partial response rather
    // than resuming a stream that no longer exists.
    let backend = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Reply),
        &make_printer(),
        false,
    );
    assert_eq!(action, InterruptAction::Continue);
}

#[test]
fn configured_tool_restart_skips_menu() {
    let action = handler(MockPromptBackend::new())
        .handle_tool_interrupt(&tool(ToolInterruptAction::Restart), &make_printer());
    assert_eq!(action, InterruptAction::RestartTool);
}

#[test]
fn configured_tool_stop_skips_menu() {
    let action = handler(MockPromptBackend::new())
        .handle_tool_interrupt(&tool(ToolInterruptAction::Stop), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: None,
        exit: true
    });
}

#[test]
fn configured_tool_respond_uses_inline_prompt() {
    let backend =
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit("use ripgrep".into())]);
    let action = handler(backend)
        .handle_tool_interrupt(&tool(ToolInterruptAction::Respond), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: Some("use ripgrep".into()),
        exit: false
    });
}

#[test]
fn tool_menu_cancelled_with_ctrl_c_escalates() {
    let handler = InterruptHandler::with_backend(InterruptedPrompts, None, ReplyEditMode::Emacs);
    let action = handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::Escalate);
}

/// `Esc` on the menu closes it and nothing more: the tools keep running, as
/// they do for `c`.
#[test]
fn tool_menu_closed_with_esc_keeps_the_tools_running() {
    // An empty mock queue reports `OperationCanceled`, which is `Esc`.
    let action = handler(MockPromptBackend::new())
        .handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer());
    assert_eq!(action, InterruptAction::Resume);
}

#[test]
fn configured_tool_respond_cancel_sends_no_custom_message() {
    // A menu-less `respond` has no menu to return to, so `Ctrl+C` falls
    // through to cancellation without a custom message (it must not loop).
    let backend = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let action = handler(backend)
        .handle_tool_interrupt(&tool(ToolInterruptAction::Respond), &make_printer());
    assert_eq!(action, InterruptAction::ToolCancelled {
        response: None,
        exit: false
    });
}

#[test]
fn configured_tool_respond_esc_keeps_the_tools_running() {
    // A menu-less `respond` has no menu to return to. `Esc` never ends work,
    // so the tools are left running rather than cancelled.
    let backend = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Back {
        current_text: "half a reply".into(),
    }]);
    let action = handler(backend)
        .handle_tool_interrupt(&tool(ToolInterruptAction::Respond), &make_printer());
    assert_eq!(action, InterruptAction::Resume);
}

/// A graceful shutdown closes the reply while it is open, and the reply reports
/// a cancel.
/// The menu the handler goes back to is not shown again, so the handler
/// escalates: `s`, which the menu would have read, stays unread.
#[test]
fn a_streaming_reply_closed_by_a_shutdown_escalates() {
    let closer = PromptCloser::new();
    let backend = ClosedDuringReply::after(['r', 's'], &closer);
    let handler = InterruptHandler::with_backend(backend, None, ReplyEditMode::Emacs);

    let action = closing_on(&closer, || {
        handler.handle_streaming_interrupt(
            &streaming(StreamingInterruptAction::Prompt),
            &make_printer(),
            true,
        )
    });

    assert_eq!(action, InterruptAction::Escalate);
}

#[test]
fn a_tool_reply_closed_by_a_shutdown_escalates() {
    // `c` is what the menu would have read: the tools would keep running.
    let closer = PromptCloser::new();
    let backend = ClosedDuringReply::after(['r', 'c'], &closer);
    let handler = InterruptHandler::with_backend(backend, None, ReplyEditMode::Emacs);

    let action = closing_on(&closer, || {
        handler.handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &make_printer())
    });

    assert_eq!(action, InterruptAction::Escalate);
}

/// A conversation in user-local storage whose query draft holds `earlier
/// draft`, with the draft's path.
fn stored_draft() -> (ReplyDraft, Utf8PathBuf, Utf8TempDir) {
    let tmp = camino_tempfile::tempdir().unwrap();
    let store = FsStorageBackend::new(&tmp.path().join(".jp"))
        .unwrap()
        .with_user_storage(&tmp.path().join("user"), None, "abc")
        .unwrap();

    let id = make_id(1_700_000_000);
    let dir = store.build_conversation_dir(&id, None, true);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("QUERY_MESSAGE.md");
    fs::write(&path, "earlier draft").unwrap();

    let at_send = Some(draft_revision("earlier draft"));
    (
        ReplyDraft::new(Some(Arc::new(store)), id, at_send),
        path,
        tmp,
    )
}

#[test]
fn esc_saves_the_unsent_reply_as_the_query_draft() {
    let (draft, path, _tmp) = stored_draft();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "half a reply\nover two lines".into(),
        }]);

    let action = handler(backend)
        .with_reply_draft(draft)
        .handle_streaming_interrupt(&streaming(StreamingInterruptAction::Prompt), &printer, true);
    printer.flush();

    assert_eq!(action, InterruptAction::Stop);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "half a reply\nover two lines"
    );
    assert_eq!(*err.lock(), "Unsent reply saved to QUERY_MESSAGE.md.\n");
}

#[test]
fn esc_saves_the_unsent_tool_response_as_the_query_draft() {
    let (draft, path, _tmp) = stored_draft();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 'c'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "use ripgrep instead".into(),
        }]);

    let action = handler(backend)
        .with_reply_draft(draft)
        .handle_tool_interrupt(&tool(ToolInterruptAction::Prompt), &printer);
    printer.flush();

    assert_eq!(action, InterruptAction::Resume);
    assert_eq!(fs::read_to_string(&path).unwrap(), "use ripgrep instead");
    assert_eq!(*err.lock(), "Unsent reply saved to QUERY_MESSAGE.md.\n");
}

#[test]
fn esc_keeps_a_query_draft_changed_during_the_turn() {
    // Another client replaced the draft while the turn ran.
    let (draft, path, _tmp) = stored_draft();
    fs::write(&path, "drafted in another client").unwrap();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "half a reply".into(),
        }]);

    let action = handler(backend)
        .with_reply_draft(draft)
        .handle_streaming_interrupt(&streaming(StreamingInterruptAction::Prompt), &printer, true);
    printer.flush();

    assert_eq!(action, InterruptAction::Stop);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "drafted in another client"
    );
    assert_eq!(
        *err.lock(),
        "⚠ QUERY_MESSAGE.md was changed elsewhere during this turn, so the unsent reply was not \
         saved.\n"
    );
}

#[test]
fn ctrl_c_leaves_the_query_draft_as_it_was() {
    // `Ctrl+C` in the reply discards what was typed. The widget hands back no
    // text for it, so there is nothing to save.
    let (draft, path, _tmp) = stored_draft();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Cancelled]);

    let action = handler(backend)
        .with_reply_draft(draft)
        .handle_streaming_interrupt(&streaming(StreamingInterruptAction::Prompt), &printer, true);
    printer.flush();

    assert_eq!(action, InterruptAction::Stop);
    assert_eq!(fs::read_to_string(&path).unwrap(), "earlier draft");
    assert_eq!(*err.lock(), "");
}

#[test]
fn esc_on_a_blank_reply_leaves_the_query_draft_as_it_was() {
    let (draft, path, _tmp) = stored_draft();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: " \n\t".into(),
        }]);

    let action = handler(backend)
        .with_reply_draft(draft)
        .handle_streaming_interrupt(&streaming(StreamingInterruptAction::Prompt), &printer, true);
    printer.flush();

    assert_eq!(action, InterruptAction::Stop);
    assert_eq!(fs::read_to_string(&path).unwrap(), "earlier draft");
    assert_eq!(*err.lock(), "");
}

#[test]
fn esc_with_no_draft_to_write_to_reports_nothing_saved() {
    // The default handler keeps no draft, as under `--no-persist`.
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Back {
            current_text: "half a reply".into(),
        }]);

    let action = handler(backend).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &printer,
        true,
    );
    printer.flush();

    assert_eq!(action, InterruptAction::Stop);
    assert_eq!(*err.lock(), "");
}

#[test]
fn compose_in_editor_opens_editor_directly() {
    // With `compose_in_editor`, `r` skips the inline widget and sends the editor
    // result directly. No reply outcomes are scripted on the prompt backend.
    let backend = MockPromptBackend::new().with_inline_responses(['r']);
    let editor = MockEditorBackend::always("written in the editor");
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Editor,
    };
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &config,
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "written in the editor".into(),
        echo: true,
    });
}

#[test]
fn compose_in_editor_empty_returns_to_menu() {
    // `true` (Editor): emptying the editor is a bail-out, so it returns to the
    // menu (not the inline widget) → `s` → Stop.
    let backend = MockPromptBackend::new().with_inline_responses(['r', 's']);
    let editor = MockEditorBackend::empty();
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Editor,
    };
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &config,
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn compose_always_spawn_failure_returns_to_menu() {
    // `"always"`: a broken editor must NOT fall back to the inline widget — it
    // returns to the menu. `r` → editor fails → menu → `s` → Stop. The scripted
    // inline reply is never consumed (no inline widget appears); landing on
    // Stop rather than Reply proves the inline path was not taken.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r', 's'])
        .with_reply_outcomes([ReplyOutcome::Submit("must not be used".into())]);
    let editor = MockEditorBackend::failing();
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Always,
    };
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &config,
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Stop);
}

#[test]
fn compose_never_uses_inline_widget() {
    // `"never"`: inline widget only (the `Ctrl+X` escape is disabled — verified
    // in `jp_inquire`'s keymap tests). `r` → inline → submit.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("inline only".into())]);
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Never,
    };
    let action = handler(backend).handle_streaming_interrupt(&config, &make_printer(), true);
    assert_eq!(action, InterruptAction::Reply {
        content: "inline only".into(),
        echo: false,
    });
}

#[test]
fn compose_in_editor_without_editor_falls_back_to_inline() {
    // `compose_in_editor` is set but no editor configured: fall back to the
    // inline widget rather than doing nothing.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("typed inline".into())]);
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Editor,
    };
    let action = handler(backend).handle_streaming_interrupt(&config, &make_printer(), true);
    assert_eq!(action, InterruptAction::Reply {
        content: "typed inline".into(),
        echo: false,
    });
}

#[test]
fn compose_in_editor_spawn_failure_falls_back_to_inline() {
    // `compose_in_editor` set, but the editor can't start: fall back to the inline
    // widget (a spawn error is not a user cancellation) rather than silently
    // backing out.
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("typed inline".into())]);
    let editor = MockEditorBackend::failing();
    let config = StreamingInterruptConfig {
        action: StreamingInterruptAction::Prompt,
        compose_in_editor: ComposeInEditor::Editor,
    };
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &config,
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "typed inline".into(),
        echo: false,
    });
}

#[test]
fn inline_editor_escape_spawn_failure_keeps_buffer() {
    // `r` -> Ctrl+X (OpenEditor) -> editor can't start -> the typed buffer is
    // kept and the widget re-prompts, so a second submit still sends the text
    // (rather than discarding it as a cancellation).
    let backend = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([
            ReplyOutcome::OpenEditor {
                current_text: "draft".into(),
            },
            ReplyOutcome::Submit("draft, then more".into()),
        ]);
    let editor = MockEditorBackend::failing();
    let action = handler_with_editor(backend, editor).handle_streaming_interrupt(
        &streaming(StreamingInterruptAction::Prompt),
        &make_printer(),
        true,
    );
    assert_eq!(action, InterruptAction::Reply {
        content: "draft, then more".into(),
        echo: false,
    });
}
