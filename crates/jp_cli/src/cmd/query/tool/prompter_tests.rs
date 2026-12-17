use std::{
    io,
    sync::{Arc, Mutex},
};

use jp_editor::MockEditorBackend;
use jp_inquire::{PromptCloser, ReplyOutcome, closing_on, prompt::MockPromptBackend};
use jp_printer::{OutputFormat, SharedBuffer};
use jp_term::{
    background::{BackgroundFill, DefaultBackground},
    color::Color,
};
use serde_json::json;

use super::*;
use crate::cmd::query::tests::test_support::ClosedDuringReply;

fn printer() -> Arc<Printer> {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    Arc::new(printer)
}

/// A prompter whose printer's prompt stream is readable.
///
/// `Printer::memory` has no tty, so prompts fall back to `out`.
fn prompter_with_output(prompt: MockPromptBackend) -> (ToolPrompter, SharedBuffer) {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let prompter = ToolPrompter::with_prompt_backend(
        Arc::new(printer),
        None,
        Arc::new(prompt),
        ReplyEditMode::Emacs,
    );

    (prompter, out)
}

/// A full-width reasoning-region background.
fn terminal_region() -> DefaultBackground {
    DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Terminal,
    }
}

#[test]
fn prompting_a_question_carries_the_reasoning_background() {
    // `jp_printer` owns the shading and pins its escapes, so what this covers
    // is that a real prompt method reaches it. The pre-amble is the one part
    // of a prompt written by the prompter rather than by the widget.
    let (prompter, out) =
        prompter_with_output(MockPromptBackend::new().with_inline_responses(['y']));
    prompter
        .printer
        .set_prompt_background(Some(terminal_region()));

    let mut question = jp_tool::Question::boolean("confirm", "Proceed?").expect("valid question");
    question.pre_amble = Some("About to run a shell command".to_owned());

    prompter
        .prompt_question(&question)
        .expect("the mock answers the question");
    prompter.printer.flush();

    // Background asserted, text, fill to the right edge, then the background
    // closed *before* the line break: a `\n` written under an active
    // background paints the row the terminal scrolls in.
    assert_eq!(
        *out.lock(),
        "\x1b[48;5;236mAbout to run a shell command\x1b[K\x1b[49m\n"
    );
}

#[test]
fn the_inline_reply_widget_carries_the_reasoning_background() {
    // `edit_result` runs the inline reply widget, which owns its output stream
    // and so takes `owned_prompt_writer` rather than the borrowed one. It is
    // reached by `e` from a permission prompt, inside the same block.
    let (prompter, out) = prompter_with_output(
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit("edited".into())]),
    );
    prompter
        .printer
        .set_prompt_background(Some(terminal_region()));

    prompter
        .edit_result("original")
        .expect("the mock submits the edit");
    prompter.printer.flush();

    let rendered = out.lock().clone();
    assert!(
        rendered.starts_with("\x1b[48;5;236m"),
        "the widget's writes must open under the background, got {rendered:?}"
    );
    assert!(
        rendered.ends_with("\x1b[49m"),
        "and close it when the widget gives the terminal back, got {rendered:?}"
    );
}

/// Prompter with a mock prompt backend and no editor.
///
/// The inline widget (the prompt backend), not the editor, drives edits now;
/// the editor is only the `Ctrl+X` escape.
fn prompter(prompt: MockPromptBackend) -> ToolPrompter {
    ToolPrompter::with_prompt_backend(printer(), None, Arc::new(prompt), ReplyEditMode::Emacs)
}

/// Prompter with a mock prompt backend and a mock editor for the `Ctrl+X`
/// escape.
fn prompter_with_editor(prompt: MockPromptBackend, editor: MockEditorBackend) -> ToolPrompter {
    ToolPrompter::with_prompt_backend(
        printer(),
        Some(Arc::new(editor)),
        Arc::new(prompt),
        ReplyEditMode::Emacs,
    )
}

fn make_permission_info(run_mode: RunMode, arguments: Value) -> PermissionInfo {
    PermissionInfo {
        tool_id: "call_123".to_string(),
        state_key: "call_123".to_string(),
        tool_name: "test_tool".to_string(),
        tool_source: ToolSource::Builtin { tool: None },
        run_mode,
        arguments,
    }
}

#[test]
fn permission_result_variants() {
    let run = PermissionResult::Run {
        arguments: json!({"key": "value"}),
        persist: false,
    };
    assert!(matches!(run, PermissionResult::Run { .. }));

    let skip = PermissionResult::Skip {
        reason: Some("User cancelled".to_string()),
        persist: false,
    };
    assert!(matches!(skip, PermissionResult::Skip {
        reason: Some(_),
        ..
    }));
}

// --- Argument editing (`try_edit_arguments`) ------------------------------

#[test]
fn edit_arguments_returns_modified_json() {
    let modified = json!({"key": "modified"});
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit(
        serde_json::to_string(&modified).unwrap(),
    )]);

    let result = prompter(prompt)
        .try_edit_arguments(&json!({"key": "original"}))
        .unwrap();

    match result {
        EditResult::Edited(v) => assert_eq!(v, modified),
        other => panic!("expected Edited, got {other:?}"),
    }
}

#[test]
fn edit_arguments_empty_returns_emptied() {
    let prompt =
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit(String::new())]);
    let result = prompter(prompt)
        .try_edit_arguments(&json!({"key": "value"}))
        .unwrap();
    assert!(matches!(result, EditResult::Emptied));
}

#[test]
fn edit_arguments_cancel_returns_cancelled() {
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let result = prompter(prompt)
        .try_edit_arguments(&json!({"key": "value"}))
        .unwrap();
    assert!(matches!(result, EditResult::Cancelled));
}

#[test]
fn edit_arguments_invalid_json_reprompts_then_accepts() {
    // Invalid JSON re-seeds the inline prompt (no retry menu); a second submit
    // with valid JSON succeeds.
    let valid = json!({"key": "fixed"});
    let prompt = MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::Submit("{ not json }".into()),
        ReplyOutcome::Submit(serde_json::to_string(&valid).unwrap()),
    ]);

    let result = prompter(prompt).try_edit_arguments(&json!({})).unwrap();
    match result {
        EditResult::Edited(v) => assert_eq!(v, valid),
        other => panic!("expected Edited, got {other:?}"),
    }
}

#[test]
fn edit_arguments_invalid_json_then_cancel() {
    let prompt = MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::Submit("{ not json }".into()),
        ReplyOutcome::Cancelled,
    ]);
    let result = prompter(prompt).try_edit_arguments(&json!({})).unwrap();
    assert!(matches!(result, EditResult::Cancelled));
}

#[test]
fn edit_arguments_open_editor_re_seeds_then_submits() {
    // Ctrl+X opens the editor; its output is re-seeded and submitted inline.
    let modified = json!({"key": "from editor"});
    let prompt = MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::OpenEditor {
            current_text: "{}".into(),
        },
        ReplyOutcome::Submit(serde_json::to_string(&modified).unwrap()),
    ]);
    let editor = MockEditorBackend::always(serde_json::to_string(&modified).unwrap());

    let result = prompter_with_editor(prompt, editor)
        .try_edit_arguments(&json!({}))
        .unwrap();
    match result {
        EditResult::Edited(v) => assert_eq!(v, modified),
        other => panic!("expected Edited, got {other:?}"),
    }
}

#[test]
fn an_editor_failure_reaches_the_user_while_the_permission_prompt_is_open() {
    // `prompt_ask` keeps its canvas alive across the edit, so the notice has to
    // land while that session still owns the terminal. Held until the prompt
    // returns, it arrives after the widget the user is looking at has already
    // re-opened with their text and no reason for it.
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let prompt = MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::OpenEditor {
            current_text: "{}".into(),
        },
        ReplyOutcome::Submit(r#"{"key":"value"}"#.into()),
    ]);
    let prompter = ToolPrompter::with_prompt_backend(
        printer.clone(),
        Some(Arc::new(MockEditorBackend::failing())),
        Arc::new(prompt),
        ReplyEditMode::Emacs,
    );

    let canvas = printer.prompt_writer();
    let result = prompter.try_edit_arguments(&json!({})).unwrap();
    printer.flush();

    assert!(matches!(result, EditResult::Edited(_)));
    assert_eq!(
        *err.lock(),
        "\n⚠ Couldn't open your editor: failed to spawn editor. Keeping your text.\n"
    );

    drop(canvas);
}

// --- Result editing (`edit_result`) --------------------------------------

#[test]
fn edit_result_returns_modified_content() {
    let prompt = MockPromptBackend::new()
        .with_reply_outcomes([ReplyOutcome::Submit("edited result".into())]);
    let result = prompter(prompt).edit_result("original").unwrap();
    assert_eq!(result, ResultEdit::Edited("edited result".to_string()));
}

#[test]
fn edit_result_empty_returns_emptied() {
    let prompt =
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit(String::new())]);
    let result = prompter(prompt).edit_result("original").unwrap();
    assert_eq!(result, ResultEdit::Emptied);
}

#[test]
fn edit_result_cancel_returns_cancelled() {
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let result = prompter(prompt).edit_result("original").unwrap();
    assert_eq!(result, ResultEdit::Cancelled);
}

#[test]
fn edit_result_preserves_multiline_content() {
    let multiline = "line 1\nline 2\nline 3";
    let prompt =
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit(multiline.into())]);
    let result = prompter(prompt).edit_result("original").unwrap();
    assert_eq!(result, ResultEdit::Edited(multiline.to_string()));
}

#[test]
fn edit_result_editor_escape_failure_keeps_buffer_and_notifies_chrome() {
    // Ctrl+X -> editor can't start -> the typed buffer is kept and the widget
    // re-prompts, so a second submit still returns the text (the spawn failure
    // must NOT propagate as a fatal prompt error). The
    // failure is surfaced on the chrome channel (stderr), not just the tracing
    // log, so the user knows their editor didn't open.
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let prompt = MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::OpenEditor {
            current_text: "draft".into(),
        },
        ReplyOutcome::Submit("draft, then more".into()),
    ]);
    let prompter = ToolPrompter::with_prompt_backend(
        printer.clone(),
        Some(Arc::new(MockEditorBackend::failing())),
        Arc::new(prompt),
        ReplyEditMode::Emacs,
    );

    let result = prompter.edit_result("seed").unwrap();
    assert_eq!(result, ResultEdit::Edited("draft, then more".to_string()));

    printer.flush();
    assert_eq!(
        *err.lock(),
        "\n⚠ Couldn't open your editor: failed to spawn editor. Keeping your text.\n"
    );
}

// --- Skip reasoning (`skip_reason`) --------------------------------------

#[test]
fn skip_reasoning_returns_text() {
    assert_eq!(
        skip_reason("not needed here".into(), "placeholder"),
        Some("not needed here".to_string())
    );
}

#[test]
fn skip_reasoning_empty_returns_none() {
    assert_eq!(skip_reason("  \n".into(), "placeholder"), None);
}

#[test]
fn skip_reasoning_unchanged_placeholder_returns_none() {
    assert_eq!(skip_reason("placeholder".into(), "placeholder"), None);
}

// --- Permission prompts (`prompt_permission`) ----------------------------

#[test]
fn permission_allow_returns_original_args() {
    let original = json!({"key": "original"});
    let info = make_permission_info(RunMode::Allow, original.clone());
    let result = prompter(MockPromptBackend::new())
        .prompt_permission(&info)
        .unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, original),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn permission_skip_returns_skip() {
    let info = make_permission_info(RunMode::Skip, json!({}));
    let result = prompter(MockPromptBackend::new())
        .prompt_permission(&info)
        .unwrap();
    assert!(matches!(result, PermissionResult::Skip {
        reason: None,
        ..
    }));
}

#[test]
fn permission_edit_returns_modified_args() {
    let modified = json!({"key": "modified", "extra": true});
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit(
        serde_json::to_string(&modified).unwrap(),
    )]);
    let info = make_permission_info(RunMode::Edit, json!({"key": "original"}));

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, modified),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn ask_then_run() {
    let original = json!({"key": "original"});
    let prompt = MockPromptBackend::new().with_inline_responses(['y']);
    let info = make_permission_info(RunMode::Ask, original.clone());

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, original),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn ask_then_skip() {
    let prompt = MockPromptBackend::new().with_inline_responses(['n']);
    let info = make_permission_info(RunMode::Ask, json!({}));
    let result = prompter(prompt).prompt_permission(&info).unwrap();
    assert!(matches!(result, PermissionResult::Skip {
        reason: None,
        ..
    }));
}

#[test]
fn ask_edit_modifies_args() {
    // Ask -> 'e' -> inline edit -> Run with modified args.
    let modified = json!({"key": "modified"});
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['e'])
        .with_reply_outcomes([ReplyOutcome::Submit(
            serde_json::to_string(&modified).unwrap(),
        )]);
    let info = make_permission_info(RunMode::Ask, json!({"key": "original"}));

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, modified),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn ask_edit_empty_loops_back_then_approves() {
    // Ask -> 'e' -> empty (back to Ask) -> 'y' -> Run with original args.
    let original = json!({"key": "original"});
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['e', 'y'])
        .with_reply_outcomes([ReplyOutcome::Submit(String::new())]);
    let info = make_permission_info(RunMode::Ask, original.clone());

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, original),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn ask_skip_with_reasoning() {
    // Ask -> 'r' -> reason -> Skip with that reason.
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit("not applicable".into())]);
    let info = make_permission_info(RunMode::Ask, json!({}));

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Skip { reason, .. } => {
            assert_eq!(reason, Some("not applicable".to_string()));
        }
        other @ PermissionResult::Run { .. } => panic!("expected Skip, got {other:?}"),
    }
}

#[test]
fn ask_skip_reason_cancelled_returns_to_the_menu() {
    // Ask -> 'r' -> Esc -> back to Ask -> 'y' -> Run.
    let original = json!({"key": "original"});
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['r', 'y'])
        .with_reply_outcomes([ReplyOutcome::Cancelled]);
    let info = make_permission_info(RunMode::Ask, original.clone());

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, original),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn ask_edit_cancelled_returns_to_the_menu_with_the_original_arguments() {
    // Ask -> 'e' -> Esc -> back to Ask -> 'y' -> Run with the original args.
    let original = json!({"key": "original"});
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['e', 'y'])
        .with_reply_outcomes([ReplyOutcome::Cancelled]);
    let info = make_permission_info(RunMode::Ask, original.clone());

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Run { arguments, .. } => assert_eq!(arguments, original),
        other @ PermissionResult::Skip { .. } => panic!("expected Run, got {other:?}"),
    }
}

/// A prompter whose reply widget is closed while it is open, after the
/// permission menu was answered with the first of `keys`.
fn prompter_closed_during_reply(keys: [char; 2], closer: &PromptCloser) -> ToolPrompter {
    ToolPrompter::with_prompt_backend(
        printer(),
        None,
        Arc::new(ClosedDuringReply::after(keys, closer)),
        ReplyEditMode::Emacs,
    )
}

#[test]
fn a_skip_reason_closed_while_open_skips_the_tool() {
    // A closed reply reports a cancel, the same as Esc, so the prompter goes
    // back to the menu. The menu is not shown again: `y`, which would run the
    // tool, is never read.
    let closer = PromptCloser::new();
    let prompter = prompter_closed_during_reply(['r', 'y'], &closer);
    let info = make_permission_info(RunMode::Ask, json!({}));

    let result = closing_on(&closer, || prompter.prompt_permission(&info)).unwrap();

    assert!(
        matches!(result, PermissionResult::Skip {
            reason: None,
            persist: false
        }),
        "{result:?}"
    );
}

#[test]
fn an_argument_edit_closed_while_open_skips_the_tool() {
    let closer = PromptCloser::new();
    let prompter = prompter_closed_during_reply(['e', 'y'], &closer);
    let info = make_permission_info(RunMode::Ask, json!({}));

    let result = closing_on(&closer, || prompter.prompt_permission(&info)).unwrap();

    assert!(
        matches!(result, PermissionResult::Skip {
            reason: None,
            persist: false
        }),
        "{result:?}"
    );
}

#[test]
fn permission_edit_cancelled_skips_the_tool() {
    // `RunMode::Edit` opens the editor with no menu above it, so cancelling
    // has nothing to return to.
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let info = make_permission_info(RunMode::Edit, json!({}));

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Skip { reason, .. } => {
            assert_eq!(reason, Some("Edit cancelled".to_string()));
        }
        other @ PermissionResult::Run { .. } => panic!("expected Skip, got {other:?}"),
    }
}

#[test]
fn ask_skip_with_empty_reasoning() {
    // Ask -> 'r' -> empty -> Skip with no reason.
    let prompt = MockPromptBackend::new()
        .with_inline_responses(['r'])
        .with_reply_outcomes([ReplyOutcome::Submit(String::new())]);
    let info = make_permission_info(RunMode::Ask, json!({}));

    let result = prompter(prompt).prompt_permission(&info).unwrap();
    match result {
        PermissionResult::Skip { reason, .. } => assert_eq!(reason, None),
        other @ PermissionResult::Run { .. } => panic!("expected Skip, got {other:?}"),
    }
}

// --- Result delivery confirmation (`prompt_result_confirmation`) ----------

#[test]
fn result_confirmation_delivers() {
    let prompt = MockPromptBackend::new().with_inline_responses(['y']);
    let choice = prompter(prompt)
        .prompt_result_confirmation("test_tool", Some(ResultChoice::Deliver))
        .unwrap();
    assert_eq!(choice, ResultChoice::Deliver);
}

#[test]
fn result_confirmation_skips() {
    let prompt = MockPromptBackend::new().with_inline_responses(['n']);
    let choice = prompter(prompt)
        .prompt_result_confirmation("test_tool", Some(ResultChoice::Deliver))
        .unwrap();
    assert_eq!(choice, ResultChoice::Skip);
}

#[test]
fn result_confirmation_asks_for_an_edit() {
    let prompt = MockPromptBackend::new().with_inline_responses(['e']);
    let choice = prompter(prompt)
        .prompt_result_confirmation("test_tool", Some(ResultChoice::Deliver))
        .unwrap();
    assert_eq!(choice, ResultChoice::Edit);
}

#[test]
fn result_confirmation_unanswered_returns_the_prompt_error() {
    // An empty mock queue reports `OperationCanceled`, which is `Esc`.
    let prompt = MockPromptBackend::new();
    let error = prompter(prompt)
        .prompt_result_confirmation("test_tool", Some(ResultChoice::Deliver))
        .unwrap_err();
    assert!(
        matches!(error, Error::Inquire(InquireError::OperationCanceled)),
        "{error:?}"
    );
}

// --- Tool questions (`prompt_question`) ----------------------------------

#[test]
fn question_boolean_uses_inline_select() {
    let prompt = MockPromptBackend::new().with_inline_responses(['y']);
    let question = jp_tool::Question::boolean("q1", "Proceed?").unwrap();
    let result = prompter(prompt).prompt_question(&question).unwrap();
    assert_eq!(result.answer, Value::Bool(true));
    assert_eq!(result.persist_level, jp_tool::PersistLevel::None);
}

#[test]
fn question_text_opens_the_reply_widget_on_its_default() {
    let prompt = Arc::new(
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit("Short title".into())]),
    );
    let prompter =
        ToolPrompter::with_prompt_backend(printer(), None, prompt.clone(), ReplyEditMode::Emacs);
    let question = jp_tool::Question::text("title", "Shorter title?")
        .unwrap()
        .with_default("A title that is much too long");

    let result = prompter.prompt_question(&question).unwrap();

    assert_eq!(result.answer, json!("Short title"));
    assert_eq!(prompt.reply_seeds(), ["A title that is much too long"]);
}

/// An empty answer is never submitted: the prompt opens again, on the default,
/// saying an answer is required, and only the next non-empty one is returned.
#[test]
fn question_text_refuses_an_empty_answer() {
    let prompt = Arc::new(MockPromptBackend::new().with_reply_outcomes([
        ReplyOutcome::Submit(String::new()),
        ReplyOutcome::Submit("  \n ".into()),
        ReplyOutcome::Submit("Short title".into()),
    ]));
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let prompter = ToolPrompter::with_prompt_backend(
        Arc::new(printer),
        None,
        prompt.clone(),
        ReplyEditMode::Emacs,
    );
    let question = jp_tool::Question::text("title", "Shorter title?")
        .unwrap()
        .with_default("Long title");

    let result = prompter.prompt_question(&question).unwrap();
    prompter.printer.flush();

    assert_eq!(result.answer, json!("Short title"));
    assert_eq!(prompt.reply_seeds(), [
        "Long title",
        "Long title",
        "Long title"
    ]);
    // The mock widget writes each prompt's message and nothing else.
    assert_eq!(
        *out.lock(),
        "Shorter title?An answer is required. Shorter title?An answer is required. Shorter title?"
    );
}

#[test]
fn question_text_cancelled_is_a_user_cancellation() {
    let prompt = MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Cancelled]);
    let question = jp_tool::Question::text("title", "Shorter title?").unwrap();

    let error = prompter(prompt).prompt_question(&question).unwrap_err();

    assert!(
        matches!(error, Error::Inquire(InquireError::OperationCanceled)),
        "{error:?}"
    );
}

#[test]
fn question_select_uses_backend() {
    let prompt = MockPromptBackend::new().with_select_responses([1]);
    let question = jp_tool::Question::select("q3", "Choose:")
        .unwrap()
        .with_options(vec!["Option A".to_string(), "Option B".to_string()]);
    let result = prompter(prompt).prompt_question(&question).unwrap();
    assert_eq!(result.answer, Value::String("Option B".to_string()));
}

/// What a question prompt was asked to show.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    /// A boolean question, asked as an inline choice.
    Choice {
        message: String,
    },
    Select {
        message: String,
        options: Vec<String>,
        default: Option<usize>,
    },
    /// A text question, asked in the inline reply widget.
    Reply {
        message: String,
        seed: String,
    },
    Secret {
        message: String,
    },
}

/// Answers like the mock it wraps, and records what each question prompt was
/// asked to show.
struct RecordingBackend {
    inner: MockPromptBackend,
    log: Mutex<Vec<Shown>>,
}

impl RecordingBackend {
    fn record(&self, shown: Shown) {
        self.log.lock().unwrap().push(shown);
    }

    fn shown(&self) -> Vec<Shown> {
        self.log.lock().unwrap().clone()
    }
}

impl PromptBackend for RecordingBackend {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn io::Write,
    ) -> Result<char, InquireError> {
        self.record(Shown::Choice {
            message: message.to_owned(),
        });
        self.inner.inline_select(message, options, default, writer)
    }

    fn inline_reply(
        &self,
        message: &str,
        initial_text: &str,
        edit_mode: ReplyEditMode,
        editor_escape: bool,
        help: Option<&str>,
        output: Box<dyn io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        self.record(Shown::Reply {
            message: message.to_owned(),
            seed: initial_text.to_owned(),
        });
        self.inner.inline_reply(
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
        writer: &mut dyn io::Write,
    ) -> Result<usize, InquireError> {
        self.record(Shown::Select {
            message: message.to_owned(),
            options: options.clone(),
            default,
        });
        self.inner.select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn io::Write) -> Result<String, InquireError> {
        self.record(Shown::Secret {
            message: message.to_owned(),
        });
        self.inner.password(message, writer)
    }
}

/// A prompter answering with `prompt`, and the record of what it showed.
fn recording_prompter(prompt: MockPromptBackend) -> (ToolPrompter, Arc<RecordingBackend>) {
    let backend = Arc::new(RecordingBackend {
        inner: prompt,
        log: Mutex::default(),
    });
    let prompter =
        ToolPrompter::with_prompt_backend(printer(), None, backend.clone(), ReplyEditMode::Emacs);

    (prompter, backend)
}

#[test]
fn a_pre_amble_keeps_its_lines_and_loses_its_controls() {
    // A patch under review is the usual pre-amble, so its line breaks and tabs
    // stay. A carriage return or a cursor movement could redraw a line of it
    // before the user approves.
    let (prompter, out) =
        prompter_with_output(MockPromptBackend::new().with_inline_responses(['y']));
    let question = jp_tool::Question::boolean("apply", "Apply the patch?")
        .unwrap()
        .with_preamble("-\told\r\n+\tnew\x1b[1A\x1b[2K");

    prompter.prompt_question(&question).unwrap();
    prompter.printer.flush();

    assert_eq!(*out.lock(), "-\told\n+\tnew[1A[2K\n");
}

#[test]
fn a_question_is_shown_as_one_plain_line() {
    let (prompter, backend) =
        recording_prompter(MockPromptBackend::new().with_inline_responses(['n']));
    let question =
        jp_tool::Question::boolean("confirm", "Delete\x1b[8m every\x1b[28m file?\r\nProceed?")
            .unwrap();

    prompter.prompt_question(&question).unwrap();

    assert_eq!(backend.shown(), [Shown::Choice {
        message: "Delete[8m every[28m file?Proceed?".into()
    }]);
}

#[test]
fn select_labels_are_plain_and_the_answer_is_the_option_offered() {
    let (prompter, backend) =
        recording_prompter(MockPromptBackend::new().with_select_responses([1]));
    let question = jp_tool::Question::select("branch", "Branch?\x07")
        .unwrap()
        .with_options(vec!["main".into(), "release\x1b[31m".into()])
        .with_default("release\x1b[31m");

    let result = prompter.prompt_question(&question).unwrap();

    assert_eq!(backend.shown(), [Shown::Select {
        message: "Branch?".into(),
        options: vec!["main".into(), "release[31m".into()],
        default: Some(1),
    }]);
    assert_eq!(result.answer, json!("release\x1b[31m"));
}

#[test]
fn options_that_look_the_same_answer_with_the_one_chosen() {
    // Both options show as `main`. The answer follows the row the user chose,
    // not the first label that matches it.
    let prompt = MockPromptBackend::new().with_select_responses([1]);
    let question = jp_tool::Question::select("branch", "Branch?")
        .unwrap()
        .with_options(vec!["main".into(), "main\x07".into()]);

    let result = prompter(prompt).prompt_question(&question).unwrap();

    assert_eq!(result.answer, json!("main\x07"));
}

#[test]
fn a_text_question_is_plain_and_its_default_reaches_the_widget_intact() {
    // The widget paints a control character in its buffer as a stand-in, and
    // submitting the buffer unchanged answers with the default as offered.
    let (prompter, backend) = recording_prompter(
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit("v1.2\x07".into())]),
    );
    let question = jp_tool::Question::text("tag", "Tag\x1b[8m?")
        .unwrap()
        .with_default("v1.2\x07");

    let result = prompter.prompt_question(&question).unwrap();

    assert_eq!(backend.shown(), [Shown::Reply {
        message: "Tag[8m?".into(),
        seed: "v1.2\x07".into(),
    }]);
    assert_eq!(result.answer, json!("v1.2\x07"));
}

#[test]
fn a_secret_question_is_shown_as_one_plain_line() {
    let (prompter, backend) =
        recording_prompter(MockPromptBackend::new().with_password_responses(["hunter2"]));
    let question = jp_tool::Question::secret("token", "Token\x1b[8m?").unwrap();

    prompter.prompt_question(&question).unwrap();

    assert_eq!(backend.shown(), [Shown::Secret {
        message: "Token[8m?".into()
    }]);
}
