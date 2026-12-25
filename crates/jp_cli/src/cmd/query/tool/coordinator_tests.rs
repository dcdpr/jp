#![expect(
    clippy::unused_async_trait_impl,
    reason = "test doubles implement async traits synchronously"
)]

use std::{
    io,
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use jp_config::{
    AppConfig,
    conversation::tool::{ToolConfig, ToolSource, style::PartialDisplayStyleConfig},
};
use jp_conversation::{Conversation, event::ChatRequest};
use jp_inquire::{
    InlineOption, ReplyEditMode, ReplyOutcome,
    prompt::{MockPromptBackend, PromptBackend},
};
use jp_mcp::{Client, server::builtin::BuiltinExecutors};
use jp_printer::{ErrChannel, OutputFormat, Printer, SharedBuffer, TerminalCapability};
use jp_process::{
    Ended, ExitCode, Finished, MockProcessRunner, ProcessOutput, ProcessRunner, ProcessSpec, Watch,
};
use jp_pty::{Size, Terminal};
use jp_tool::{InvocationContext, ToolDefinition, ToolDocs};
use jp_workspace::{ConversationLock, Workspace};
use schematic::Config as _;
use serde_json::json;
use tokio::sync::Notify;

use super::*;
use crate::{
    access::approvals::ApprovalStore,
    cmd::query::{
        draft::ReplyDraft,
        tests::test_support::ClosedDuringReply,
        tool::{
            executor::{
                Executor,
                tests::test_support::{MockExecutor, ScriptedFanOut, TestExecutorSource},
            },
            inquiry::{InquiryBackend, tests::test_support::MockInquiryBackend},
            mcp_executor::TerminalExecutorSource,
        },
        turn::TurnCoordinator,
    },
    render::tool::ToolRenderer,
    signals::tests::test_support::detached_router,
};

fn empty_executor_source() -> Box<dyn ExecutorSource> {
    Box::new(TestExecutorSource::new())
}

/// A lock on an empty in-memory conversation, for a permission phase whose
/// calls ask no questions and so record nothing on it.
fn test_lock() -> (Workspace, ConversationLock) {
    let config = Arc::new(jp_config::AppConfig::new_test());
    let mut workspace = Workspace::in_memory(Utf8PathBuf::new());
    let id = workspace.create_conversation(Conversation::default(), config);
    let handle = workspace.acquire_conversation(&id).unwrap();
    let lock = workspace.test_lock(handle);
    (workspace, lock)
}

fn strip_ansi(text: &str) -> String {
    String::from_utf8(strip_ansi_escapes::strip(text)).expect("valid utf-8 after stripping ANSI")
}

#[test]
fn test_is_prompting_default_false() {
    let coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    assert!(!coordinator.is_prompting());
}

#[test]
fn test_is_prompting_derived_from_states() {
    let mut coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );

    // No tools = not prompting
    assert!(!coordinator.is_prompting());

    // Add a tool in Pending state = not prompting
    coordinator.set_tool_state("tool_1", ToolCallState::Queued);
    assert!(!coordinator.is_prompting());

    // Add a tool in Running state = not prompting
    coordinator.set_tool_state("tool_1", ToolCallState::Running);
    assert!(!coordinator.is_prompting());

    // Set to AwaitingPermission = prompting
    coordinator.set_tool_state("tool_1", ToolCallState::AwaitingPermission);
    assert!(coordinator.is_prompting());

    // Set to AwaitingInput = prompting
    coordinator.set_tool_state("tool_1", ToolCallState::AwaitingInput);
    assert!(coordinator.is_prompting());

    // Set to AwaitingResultEdit = prompting
    coordinator.set_tool_state("tool_1", ToolCallState::AwaitingResultEdit);
    assert!(coordinator.is_prompting());

    // Set to Completed = not prompting
    coordinator.set_tool_state("tool_1", ToolCallState::Completed);
    assert!(!coordinator.is_prompting());
}

#[test]
fn test_is_prompting_any_tool() {
    let mut coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );

    // Multiple tools, none prompting
    coordinator.set_tool_state("tool_1", ToolCallState::Running);
    coordinator.set_tool_state("tool_2", ToolCallState::Completed);
    coordinator.set_tool_state("tool_3", ToolCallState::Queued);
    assert!(!coordinator.is_prompting());

    // One tool prompting = is_prompting returns true
    coordinator.set_tool_state("tool_2", ToolCallState::AwaitingInput);
    assert!(coordinator.is_prompting());
}

#[test]
fn test_tool_call_state_is_prompting() {
    assert!(!ToolCallState::Queued.is_prompting());
    assert!(ToolCallState::AwaitingPermission.is_prompting());
    assert!(!ToolCallState::Running.is_prompting());
    assert!(ToolCallState::AwaitingInput.is_prompting());
    assert!(ToolCallState::AwaitingResultEdit.is_prompting());
    assert!(!ToolCallState::Completed.is_prompting());
}

#[test]
fn test_cancel_does_not_panic() {
    let coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    // Should not panic
    coordinator.cancel();
    // Calling cancel multiple times should also not panic
    coordinator.cancel();
}

#[test]
fn test_result_mode_default() {
    let coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    // Non-existent tool returns default (Allow)
    assert_eq!(
        coordinator.result_mode("nonexistent_tool"),
        ResultMode::Allow
    );
}

#[test]
fn test_result_mode_with_configured_tool() {
    use jp_config::conversation::tool::{ToolConfig, ToolSource};
    use schematic::Config as _;

    // Create a tool config with a specific result mode
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            result: Some(ResultMode::Ask),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("my_tool".to_string(), tool_config);

    let coordinator = ToolCoordinator::new(tools_config, empty_executor_source());

    // Configured tool returns the configured mode
    assert_eq!(coordinator.result_mode("my_tool"), ResultMode::Ask);

    // Non-existent tool still returns default
    assert_eq!(coordinator.result_mode("other_tool"), ResultMode::Allow);
}

/// A tool the model named but the config never declared reads its membership
/// from the `*` defaults block, the same place replay reads it from.
///
/// A model can emit a name it was never offered, and `tool_definitions` builds
/// the offered set from this very map, so the name arrives here with no entry
/// to consult.
#[test]
fn joins_reasoning_falls_back_to_the_defaults_block_for_an_unconfigured_tool() {
    let mut tools = jp_config::AppConfig::new_test().conversation.tools;
    tools.defaults.style.joins_reasoning = false;

    let coordinator = ToolCoordinator::new(tools, empty_executor_source());

    assert!(!coordinator.joins_reasoning("a_tool_the_model_invented"));
}

#[test]
fn test_question_target_nonexistent_tool() {
    let coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    // Non-existent tool returns None
    assert!(
        coordinator
            .question_target("nonexistent_tool", "any_question")
            .is_none()
    );
}

#[test]
fn test_question_target_with_configured_question() {
    use jp_config::conversation::tool::{QuestionTarget, ToolConfig, ToolSource};
    use schematic::Config as _;

    // Create a tool config with a question
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            questions: indexmap::indexmap! {
                "confirm".to_string() => jp_config::conversation::tool::PartialQuestionConfig {
                    target: Some(QuestionTarget::Assistant(Box::default())),
                    answer: None,
                }
            }
            .into(),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("my_tool".to_string(), tool_config);

    let coordinator = ToolCoordinator::new(tools_config, empty_executor_source());

    // Configured question returns the target
    assert_eq!(
        coordinator.question_target("my_tool", "confirm"),
        Some(QuestionTarget::Assistant(Box::default()))
    );

    // Non-existent question returns None
    assert!(
        coordinator
            .question_target("my_tool", "other_question")
            .is_none()
    );
}

#[test]
fn test_static_answer_nonexistent_tool() {
    let coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    assert!(
        coordinator
            .static_answer("nonexistent_tool", "any_question")
            .is_none()
    );
}

#[test]
fn test_static_answer_with_configured_answer() {
    use jp_config::conversation::tool::{QuestionTarget, ToolConfig, ToolSource};
    use schematic::Config as _;

    // Create a tool config with a question that has a static answer
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            questions: indexmap::indexmap! {
                "confirm".to_string() => jp_config::conversation::tool::PartialQuestionConfig {
                    target: Some(QuestionTarget::User),
                    answer: Some(serde_json::json!(true)),
                },
                "no_answer".to_string() => jp_config::conversation::tool::PartialQuestionConfig {
                    target: Some(QuestionTarget::User),
                    answer: None,
                }
            }
            .into(),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("my_tool".to_string(), tool_config);

    let coordinator = ToolCoordinator::new(tools_config, empty_executor_source());

    // Question with static answer returns the answer
    assert_eq!(
        coordinator.static_answer("my_tool", "confirm"),
        Some(serde_json::json!(true))
    );

    // Question without static answer returns None
    assert!(coordinator.static_answer("my_tool", "no_answer").is_none());

    // Non-existent question returns None
    assert!(
        coordinator
            .static_answer("my_tool", "nonexistent")
            .is_none()
    );
}

/// Build a coordinator around a single tool with the given parameter style.
fn coordinator_with_style(name: &str, parameters: ParametersStyle) -> ToolCoordinator {
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            style: Some(PartialDisplayStyleConfig {
                parameters: Some(parameters),
                ..Default::default()
            }),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert(name.to_owned(), tool_config);
    ToolCoordinator::new(tools_config, empty_executor_source())
}

#[test]
fn test_pre_render_for_prompt_function_call_fires_before_approval() {
    // Regression test for the bug where `fs_delete_file`-style tools
    // (built-in parameter style + `run = "ask"`) showed the permission prompt
    // without first rendering the arguments. Deferral exists to hold back a
    // side-effecting custom formatter, and must not suppress rendering for the
    // pure built-in styles.
    let coordinator = coordinator_with_style("fs_delete_file", ParametersStyle::FunctionCall);

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let tool_renderer = ToolRenderer::new(
        ErrChannel::new(printer.clone()),
        jp_config::AppConfig::new_test().style,
    );

    let mut args = Map::new();
    args.insert("path".into(), Value::String("src/foo.rs".into()));
    let executor = MockExecutor::completed("call-1", "fs_delete_file", "done")
        .with_arguments(args)
        .with_permission_info(PermissionInfo {
            tool_id: "call-1".into(),
            state_key: "call-1".into(),
            tool_name: "fs_delete_file".into(),
            tool_source: ToolSource::Builtin { tool: None },
            run_mode: RunMode::Ask,
            arguments: Value::Object(Map::new()),
        });

    let result = coordinator.pre_render_for_prompt(&executor, &tool_renderer);

    // Built-in styles print their arguments inline, so they render before the
    // prompt and produce no content for the caller to persist.
    assert!(
        matches!(result, PreRender::Ready(None)),
        "pre-render should fire for FunctionCall style, got: {result:?}"
    );

    printer.flush();
    assert_eq!(
        strip_ansi(&stderr.lock()),
        "Calling tool fs_delete_file(path: \"src/foo.rs\")\n"
    );
}

#[test]
fn test_pre_render_for_prompt_custom_defers_until_the_service_formats() {
    // Counterpart to the test above: a Custom formatter is a user-controlled
    // command run by the execution service, so until the service reports its
    // output there is nothing to show and rendering defers.
    use jp_config::conversation::tool::CommandConfigOrString;

    let coordinator = coordinator_with_style(
        "custom_tool",
        ParametersStyle::Custom(CommandConfigOrString::String("echo SHOULD-NOT-RUN".into())),
    );

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let tool_renderer = ToolRenderer::new(
        ErrChannel::new(printer.clone()),
        jp_config::AppConfig::new_test().style,
    );

    // A mock executor never formats arguments, standing in for a service that
    // has not run the formatter yet.
    let executor = MockExecutor::completed("call-1", "custom_tool", "done");
    let result = coordinator.pre_render_for_prompt(&executor, &tool_renderer);

    assert!(
        matches!(result, PreRender::Deferred),
        "an unformatted Custom style should defer rendering, got: {result:?}"
    );

    printer.flush();
    // Nothing at all is printed: not the formatter's output, and not a header
    // with nothing under it.
    assert_eq!(strip_ansi(&stderr.lock()), "");
}

/// A tool that formats its own arguments runs a program to do so, exactly as a
/// configured command does, so it defers the same way.
#[test]
fn test_pre_render_for_prompt_tool_style_defers_until_the_service_formats() {
    let coordinator = coordinator_with_style("ticket_create", ParametersStyle::Tool);

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let tool_renderer = ToolRenderer::new(
        ErrChannel::new(printer.clone()),
        jp_config::AppConfig::new_test().style,
    );

    let executor = MockExecutor::completed("call-1", "ticket_create", "done");
    let result = coordinator.pre_render_for_prompt(&executor, &tool_renderer);

    assert!(
        matches!(result, PreRender::Deferred),
        "an unformatted tool style should defer rendering, got: {result:?}"
    );

    printer.flush();
    assert_eq!(strip_ansi(&stderr.lock()), "");
}

/// Take `requests` from arrival to their responses through `coordinator`, as
/// the turn loop does once the response has finished streaming.
///
/// Prompts are answered by `prompts`, and questions routed to the assistant by
/// `inquiries`.
async fn drive(
    coordinator: &mut ToolCoordinator,
    requests: Vec<ToolCallRequest>,
    prompts: Arc<dyn PromptBackend>,
    inquiries: Arc<dyn DynInquiryBackend>,
    turn_state: &mut TurnState,
    conv: &mut ConversationMut,
    printer: &Arc<Printer>,
) -> ExecutionResult {
    let style = jp_config::AppConfig::new_test().style;
    drive_styled(
        coordinator,
        requests,
        prompts,
        inquiries,
        turn_state,
        conv,
        printer,
        style,
    )
    .await
}

/// [`drive`], rendering with `style`.
async fn drive_styled(
    coordinator: &mut ToolCoordinator,
    requests: Vec<ToolCallRequest>,
    prompts: Arc<dyn PromptBackend>,
    inquiries: Arc<dyn DynInquiryBackend>,
    turn_state: &mut TurnState,
    conv: &mut ConversationMut,
    printer: &Arc<Printer>,
    style: jp_config::style::StyleConfig,
) -> ExecutionResult {
    let mut renderer = ToolRenderer::new(ErrChannel::new(printer.clone()), style.clone());
    let prompter = Arc::new(ToolPrompter::with_prompt_backend(
        printer.clone(),
        None,
        Arc::clone(&prompts),
        ReplyEditMode::Emacs,
    ));
    let mut host = Host {
        prompter: &prompter,
        inquiry_backend: &inquiries,
        conv,
        turn_state,
        renderer: &mut renderer,
        printer,
        interactive: true,
    };
    for request in requests {
        coordinator.submit(request, &mut host);
    }

    let router = detached_router();
    let mut turn_coordinator = TurnCoordinator::new(printer.clone(), style, None, None, None);
    let mut interrupt_ui = InterruptUi {
        turn_coordinator: &mut turn_coordinator,
        printer,
        backend: prompts.as_ref(),
        editor: None,
        edit_mode: ReplyEditMode::default(),
        reply_draft: ReplyDraft::none(),
    };
    coordinator
        .finish(
            &mut host,
            &router,
            &mut interrupt_ui,
            &mut TurnInterrupts::none(),
        )
        .await
}

/// Minimal `Executor` whose `set_arguments` actually mutates state.
///
/// `MockExecutor::set_arguments` is a no-op, which is fine for tests that don't
/// exercise the prompt-edit path but useless for verifying the
/// pre-render-invalidation logic around the approval prompt.
struct EditableExecutor {
    tool_id: String,
    tool_name: String,
    arguments: std::sync::Mutex<Map<String, Value>>,
    permission_info: PermissionInfo,
}

impl Executor for EditableExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }
    fn tool_name(&self) -> &str {
        &self.tool_name
    }
    fn arguments(&self) -> Map<String, Value> {
        self.arguments.lock().unwrap().clone()
    }
    fn permission_info(&self) -> Option<PermissionInfo> {
        Some(self.permission_info.clone())
    }
    fn set_arguments(&self, args: Value) {
        if let Value::Object(map) = args {
            *self.arguments.lock().unwrap() = map;
        }
    }
    async fn execute(
        &self,
        _answers: &IndexMap<String, Value>,
        _cancellation_token: tokio_util::sync::CancellationToken,
        _stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        ExecutorResult::Completed(ToolCallResponse {
            id: self.tool_id.clone(),
            result: Ok(format!("deleted {}", Executor::arguments(self)["path"])),
        })
    }
}

#[tokio::test]
async fn an_edit_at_the_approval_prompt_draws_the_call_again() {
    // Regression: when the user picks `e` (edit) at the approval prompt and
    // changes arguments, the call drawn before the prompt would otherwise
    // remain as the rendered-of-record while the executor runs the post-edit
    // args. Verify the call is drawn again with the args that will execute.
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            run: Some(RunMode::Ask),
            style: Some(PartialDisplayStyleConfig {
                parameters: Some(ParametersStyle::FunctionCall),
                inline_results: Some(jp_config::conversation::tool::style::InlineResults::Off),
                results_file_link: Some(jp_config::conversation::tool::style::LinkStyle::Off),
                ..Default::default()
            }),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("fs_delete_file".to_string(), tool_config);

    let source = TestExecutorSource::new().with_executor("fs_delete_file", |request| {
        Box::new(EditableExecutor {
            tool_id: request.id.clone(),
            tool_name: request.name.clone(),
            arguments: std::sync::Mutex::new(request.arguments.clone()),
            permission_info: PermissionInfo {
                tool_id: request.id.clone(),
                state_key: request.id.clone(),
                tool_name: request.name.clone(),
                tool_source: ToolSource::Builtin { tool: None },
                run_mode: RunMode::Ask,
                arguments: Value::Object(request.arguments),
            },
        })
    });
    let mut coordinator = ToolCoordinator::new(tools_config, Box::new(source));

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);

    // The prompt backend picks `e` (edit arguments) and supplies the post-edit
    // JSON through the inline reply widget.
    let post_edit = serde_json::json!({"path": "src/bar.rs"});
    let prompts = MockPromptBackend::new()
        .with_inline_responses(['e'])
        .with_reply_outcomes([ReplyOutcome::Submit(
            serde_json::to_string(&post_edit).unwrap(),
        )]);

    let mut turn_state = TurnState::default();
    let (_workspace, lock) = test_lock();
    let result = drive(
        &mut coordinator,
        vec![ToolCallRequest {
            id: "call_1".into(),
            name: "fs_delete_file".into(),
            arguments: json!({"path": "src/foo.rs"}).as_object().unwrap().clone(),
        }],
        Arc::new(prompts),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut lock.as_mut(),
        &printer,
    )
    .await;

    assert_eq!(
        result.reviews["call_1"].response,
        ToolCallResponse {
            id: "call_1".into(),
            result: Ok("deleted \"src/bar.rs\"".into()),
        },
        "the call runs with the post-edit args"
    );

    printer.flush();
    assert_eq!(
        strip_ansi(&stderr.lock()),
        "Calling tool fs_delete_file(path: \"src/foo.rs\")\nCalling tool fs_delete_file(path: \
         \"src/bar.rs\")\n"
    );
}

/// An executor that runs without asking, and returns `output` once `delay` has
/// passed.
struct DelayedExecutor {
    tool_id: String,
    tool_name: String,
    delay: Duration,
    output: &'static str,
}

impl Executor for DelayedExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }
    fn tool_name(&self) -> &str {
        &self.tool_name
    }
    fn arguments(&self) -> Map<String, Value> {
        Map::new()
    }
    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }
    fn set_arguments(&self, _args: Value) {}
    async fn execute(
        &self,
        _answers: &IndexMap<String, Value>,
        _cancellation_token: tokio_util::sync::CancellationToken,
        _stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        tokio::time::sleep(self.delay).await;
        ExecutorResult::Completed(ToolCallResponse {
            id: self.tool_id.clone(),
            result: Ok(self.output.to_owned()),
        })
    }
}

/// A tool that runs without asking, shows its whole result, and delivers it as
/// `result` says.
fn shown_tool(result: ResultMode) -> ToolConfig {
    ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            run: Some(RunMode::Allow),
            result: Some(result),
            style: Some(PartialDisplayStyleConfig {
                parameters: Some(ParametersStyle::FunctionCall),
                inline_results: Some(jp_config::conversation::tool::style::InlineResults::Full),
                results_file_link: Some(jp_config::conversation::tool::style::LinkStyle::Off),
                ..Default::default()
            }),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config")
}

/// The seconds on a kept progress line, which the clock decides, replaced by
/// `N` once they are checked to be a number.
fn mask_elapsed(row: &str) -> String {
    let Some(secs) = row
        .strip_prefix("⏱ Ran for ")
        .and_then(|rest| rest.strip_suffix('s'))
    else {
        return row.to_owned();
    };
    secs.parse::<f64>()
        .unwrap_or_else(|_| panic!("seconds in {row:?}"));
    "⏱ Ran for Ns".to_owned()
}

/// With `style.tool_call.progress.keep`, the progress row is replaced by how
/// long the calls ran once the last of them returns: below the results of the
/// calls that returned before it, and above its own.
#[tokio::test]
async fn kept_progress_sits_above_the_last_calls_result() {
    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("fast_tool".to_owned(), shown_tool(ResultMode::Allow));
    tools_config.insert("slow_tool".to_owned(), shown_tool(ResultMode::Allow));

    let delayed = |delay, output| {
        move |request: ToolCallRequest| {
            Box::new(DelayedExecutor {
                tool_id: request.id,
                tool_name: request.name,
                delay,
                output,
            }) as Box<dyn DynExecutor>
        }
    };
    // The slow call returns long after the fast one, so the fast call's result
    // is rendered first.
    let source = TestExecutorSource::new()
        .with_executor("fast_tool", delayed(Duration::ZERO, "fast done"))
        .with_executor(
            "slow_tool",
            delayed(Duration::from_millis(300), "slow done"),
        );
    let mut coordinator = ToolCoordinator::new(tools_config, Box::new(source));

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
    );
    let mut style = jp_config::AppConfig::new_test().style;
    style.tool_call.progress.show = true;
    style.tool_call.progress.delay_secs = 0;
    style.tool_call.progress.keep = true;

    let request = |id: &str, name: &str| ToolCallRequest {
        id: id.into(),
        name: name.into(),
        arguments: Map::new(),
    };
    let mut turn_state = TurnState::default();
    let (_workspace, lock) = test_lock();
    drive_styled(
        &mut coordinator,
        vec![
            request("call_1", "fast_tool"),
            request("call_2", "slow_tool"),
        ],
        Arc::new(MockPromptBackend::new()),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut lock.as_mut(),
        &printer,
        style,
    )
    .await;
    printer.flush();

    let terminal = Terminal::modelled(Size::new(24, 80));
    let mut writer = terminal.writer().expect("a modelled terminal is writable");
    io::Write::write_all(&mut writer, stderr.lock().as_bytes())
        .expect("the model takes every byte");
    let rows: Vec<String> = terminal
        .screen()
        .used()
        .iter()
        .map(|row| mask_elapsed(row))
        .collect();

    assert_eq!(rows, [
        "Calling tool fast_tool",
        "Calling tool slow_tool",
        "",
        "fast done",
        "",
        "⏱ Ran for Ns",
        "",
        "slow done",
    ]);
}

/// Answers inline selects from `answers`, first writing `[prompt: <message>]`
/// to `stderr`, where the widget would draw it.
struct MarkingPrompts {
    stderr: SharedBuffer,
    answers: std::sync::Mutex<VecDeque<char>>,
}

impl PromptBackend for MarkingPrompts {
    fn inline_select(
        &self,
        message: &str,
        _options: Vec<InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn io::Write,
    ) -> Result<char, InquireError> {
        self.stderr
            .lock()
            .push_str(&format!("[prompt: {}]\n", strip_ansi(message)));
        self.answers
            .lock()
            .unwrap()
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
        _output: Box<dyn io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        Err(InquireError::OperationCanceled)
    }

    fn select(
        &self,
        _message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn io::Write,
    ) -> Result<usize, InquireError> {
        Err(InquireError::OperationCanceled)
    }

    fn password(
        &self,
        _message: &str,
        _writer: &mut dyn io::Write,
    ) -> Result<String, InquireError> {
        Err(InquireError::OperationCanceled)
    }
}

/// A result reviewed with `result = "ask"` is asked about only once every call
/// has returned, so the kept progress line sits above every question.
///
/// The fast call returns first; were its question served then, the slow call's
/// line would be written after it, between the fast question and its result.
#[tokio::test]
async fn results_are_reviewed_once_every_call_has_returned() {
    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("fast_tool".to_owned(), shown_tool(ResultMode::Ask));
    tools_config.insert("slow_tool".to_owned(), shown_tool(ResultMode::Ask));

    let delayed = |delay, output| {
        move |request: ToolCallRequest| {
            Box::new(DelayedExecutor {
                tool_id: request.id,
                tool_name: request.name,
                delay,
                output,
            }) as Box<dyn DynExecutor>
        }
    };
    let source = TestExecutorSource::new()
        .with_executor("fast_tool", delayed(Duration::ZERO, "fast done"))
        .with_executor(
            "slow_tool",
            delayed(Duration::from_millis(300), "slow done"),
        );
    let mut coordinator = ToolCoordinator::new(tools_config, Box::new(source));

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
    );
    let mut style = jp_config::AppConfig::new_test().style;
    style.tool_call.progress.show = true;
    style.tool_call.progress.delay_secs = 0;
    style.tool_call.progress.keep = true;

    let prompts = MarkingPrompts {
        stderr: Arc::clone(&stderr),
        answers: std::sync::Mutex::new(VecDeque::from(['y', 'y'])),
    };
    let request = |id: &str, name: &str| ToolCallRequest {
        id: id.into(),
        name: name.into(),
        arguments: Map::new(),
    };
    let mut turn_state = TurnState::default();
    let (_workspace, lock) = test_lock();
    drive_styled(
        &mut coordinator,
        vec![
            request("call_1", "fast_tool"),
            request("call_2", "slow_tool"),
        ],
        Arc::new(prompts),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut lock.as_mut(),
        &printer,
        style,
    )
    .await;
    printer.flush();

    let terminal = Terminal::modelled(Size::new(24, 80));
    let mut writer = terminal.writer().expect("a modelled terminal is writable");
    io::Write::write_all(&mut writer, stderr.lock().as_bytes())
        .expect("the model takes every byte");
    let rows: Vec<String> = terminal
        .screen()
        .used()
        .iter()
        .map(|row| mask_elapsed(row))
        .collect();

    assert_eq!(rows, [
        "Calling tool fast_tool",
        "Calling tool slow_tool",
        "⏱ Ran for Ns",
        "[prompt: Deliver fast_tool result to assistant?]",
        "",
        "fast done",
        "[prompt: Deliver slow_tool result to assistant?]",
        "",
        "slow done",
    ]);
}

/// A call carrying two operations of `my_tool`, which asks before running.
///
/// Each operation's executor records in `settlements` what it is settled with;
/// the call is recorded with `folded`.
fn fanned_out_source(
    settlements: &Arc<std::sync::Mutex<Vec<Review>>>,
    folded: &ToolCallResponse,
) -> TestExecutorSource {
    let (settlements, folded) = (Arc::clone(settlements), folded.clone());
    TestExecutorSource::new().with_call("my_tool", move |request| {
        let operations = (0..2)
            .map(|op| {
                Box::new(
                    MockExecutor::completed(&request.id, &request.name, &format!("ran {op}"))
                        .for_operation(op)
                        .with_settlements(Arc::clone(&settlements))
                        .with_permission_info(PermissionInfo {
                            tool_id: request.id.clone(),
                            state_key: format!("{}#{op}", request.id),
                            tool_name: request.name.clone(),
                            tool_source: ToolSource::Builtin { tool: None },
                            run_mode: RunMode::Ask,
                            arguments: Value::Object(Map::new()),
                        }),
                ) as Box<dyn DynExecutor>
            })
            .collect();
        CallExecutors {
            operations,
            fan_out: Some(Arc::new(ScriptedFanOut(folded.clone()))),
        }
    })
}

fn ask_tools() -> ToolsConfig {
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            run: Some(RunMode::Ask),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");
    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("my_tool".to_string(), tool_config);
    tools_config
}

/// Each operation of a fanned-out call is asked about and settled on its own,
/// and the call is recorded once, with the response its operations fold into.
///
/// The prompt state check is the regression this guards: every prompt state
/// change has to name the operation, not the tool call id the operations share.
/// A prompt state left under the shared id makes `is_prompting` report true for
/// the rest of the turn, so every Ctrl-C is declined as though a prompt were
/// still open and the tool cancellation menu never appears.
#[tokio::test]
async fn a_fanned_out_call_asks_about_each_operation_and_records_once() {
    let settlements = Arc::new(std::sync::Mutex::new(Vec::new()));
    let folded = ToolCallResponse {
        id: "call_1".into(),
        result: Ok("[1/2] ok\nran 0\n\n[2/2] ok\nran 1\n".into()),
    };
    let mut coordinator = ToolCoordinator::new(
        ask_tools(),
        Box::new(fanned_out_source(&settlements, &folded)),
    );
    let printer = Arc::new(Printer::sink());
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    let mut turn_state = TurnState::default();

    let result = drive(
        &mut coordinator,
        vec![ToolCallRequest {
            id: "call_1".into(),
            name: "my_tool".into(),
            arguments: Map::new(),
        }],
        // One approval per operation.
        Arc::new(MockPromptBackend::new().with_inline_responses(['y', 'y'])),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut conv,
        &printer,
    )
    .await;

    assert_eq!(result.outcome, ExecutionOutcome::Completed);
    assert_eq!(
        result
            .reviews
            .iter()
            .map(|(id, review)| (id.as_str(), review.response.clone()))
            .collect::<Vec<_>>(),
        vec![("call_1", folded)],
        "the call is recorded once, with its folded response"
    );

    let mut settled = settlements
        .lock()
        .unwrap()
        .iter()
        .map(|review| review.response.result.clone())
        .collect::<Vec<_>>();
    settled.sort();
    assert_eq!(
        settled,
        vec![Ok("ran 0".to_owned()), Ok("ran 1".to_owned())],
        "each operation is settled with its own result"
    );

    assert!(
        !coordinator.is_prompting(),
        "no prompt state is left behind once the operations are approved"
    );
}

/// A call that finds the Host's connection to the JP MCP Server gone when it is
/// submitted.
struct Disconnected {
    tool_id: String,
    tool_name: String,

    /// What the call waits for before reporting the lost connection, if
    /// anything.
    after: Option<Arc<Notify>>,
}

impl Executor for Disconnected {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }

    fn tool_name(&self) -> &str {
        &self.tool_name
    }

    fn arguments(&self) -> Map<String, Value> {
        Map::new()
    }

    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }

    fn set_arguments(&self, _: Value) {}

    async fn prepare(&self, _: bool, _: CancellationToken) -> ExecutorResult {
        if let Some(after) = &self.after {
            after.notified().await;
        }
        ExecutorResult::Failed(ExecutorError::ConnectionLost(Box::new(io::Error::other(
            "Session expired (HTTP 404)",
        ))))
    }

    async fn execute(
        &self,
        _: &IndexMap<String, Value>,
        _: CancellationToken,
        _: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        panic!("a call that was never admitted must not be released")
    }
}

/// Once the Host's connection to the JP MCP Server is lost, nothing in the
/// batch can run: every call is recorded as not executed, none is put to the
/// user, and the batch reports the lost connection so the turn ends.
///
/// The second call asks before running, and the prompt backend holds no answer:
/// a prompt shown for it would settle it as a failed prompt instead.
#[tokio::test]
async fn a_lost_connection_settles_every_call_without_asking() {
    let mut tools = ask_tools();
    tools.insert(
        "lost_tool".to_owned(),
        ToolConfig::from_partial(
            serde_json::from_value(json!({"source": "builtin", "run": "allow"})).unwrap(),
            vec![],
        )
        .unwrap(),
    );
    let source = TestExecutorSource::new()
        .with_executor("lost_tool", |request| {
            Box::new(Disconnected {
                tool_id: request.id,
                tool_name: request.name,
                after: None,
            })
        })
        .with_executor("my_tool", |request| {
            Box::new(
                MockExecutor::completed(&request.id, &request.name, "ran").with_permission_info(
                    PermissionInfo {
                        tool_id: request.id.clone(),
                        state_key: request.id.clone(),
                        tool_name: request.name.clone(),
                        tool_source: ToolSource::Builtin { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(Map::new()),
                    },
                ),
            )
        });
    let mut coordinator = ToolCoordinator::new(tools, Box::new(source));
    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let (_workspace, lock) = test_lock();
    let mut turn_state = TurnState::default();

    let result = drive(
        &mut coordinator,
        vec![
            ToolCallRequest {
                id: "call_1".into(),
                name: "lost_tool".into(),
                arguments: Map::new(),
            },
            ToolCallRequest {
                id: "call_2".into(),
                name: "my_tool".into(),
                arguments: Map::new(),
            },
        ],
        Arc::new(MockPromptBackend::new()),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut lock.as_mut(),
        &printer,
    )
    .await;

    assert_eq!(result.outcome, ExecutionOutcome::ConnectionLost);
    assert_eq!(
        result
            .reviews
            .iter()
            .map(|(id, review)| (id.as_str(), review.response.result.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                "call_1",
                Err(
                    "Tool 'lost_tool' was not executed: JP could not complete the call. You may \
                     retry it."
                        .to_owned()
                )
            ),
            (
                "call_2",
                Err(
                    "Tool 'my_tool' was not executed: JP could not complete the call. You may \
                     retry it."
                        .to_owned()
                )
            ),
        ]
    );
    printer.flush();
    assert_eq!(strip_ansi(&stderr.lock()), "");
}

/// Drive two tool calls where the stream drops while the first call's approval
/// prompt is open.
///
/// Returns the [`ExecutionResult`] and whether `drive` completed before any
/// answer was sent.
/// If `drive` is still waiting after 500ms, sends `'y'` on `answer` and awaits
/// completion.
async fn lose_the_connection_with_a_prompt_open(
    prompts: Arc<HeldPromptBackend>,
    answer: std::sync::mpsc::Sender<char>,
) -> (ExecutionResult, bool) {
    let mut tools = ask_tools();
    tools.insert(
        "lost_tool".to_owned(),
        ToolConfig::from_partial(
            serde_json::from_value(json!({"source": "builtin", "run": "allow"})).unwrap(),
            vec![],
        )
        .unwrap(),
    );
    // The connection is lost only once the first call's approval prompt is
    // open, so the loss always lands while it is waiting for an answer.
    let opened = Arc::clone(&prompts.opened);
    let source = TestExecutorSource::new()
        .with_executor("my_tool", |request| {
            Box::new(
                MockExecutor::completed(&request.id, &request.name, "ran").with_permission_info(
                    PermissionInfo {
                        tool_id: request.id.clone(),
                        state_key: request.id.clone(),
                        tool_name: request.name.clone(),
                        tool_source: ToolSource::Builtin { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(Map::new()),
                    },
                ),
            )
        })
        .with_executor("lost_tool", move |request| {
            Box::new(Disconnected {
                tool_id: request.id,
                tool_name: request.name,
                after: Some(Arc::clone(&opened)),
            })
        });
    let mut coordinator = ToolCoordinator::new(tools, Box::new(source));
    let printer = Arc::new(Printer::sink());
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    let mut turn_state = TurnState::default();

    let driving = drive(
        &mut coordinator,
        vec![
            ToolCallRequest {
                id: "call_1".into(),
                name: "my_tool".into(),
                arguments: Map::new(),
            },
            ToolCallRequest {
                id: "call_2".into(),
                name: "lost_tool".into(),
                arguments: Map::new(),
            },
        ],
        prompts.clone(),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut conv,
        &printer,
    );
    tokio::pin!(driving);

    if let Ok(result) = tokio::time::timeout(Duration::from_millis(500), &mut driving).await {
        return (result, true);
    }

    answer.send('y').unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), driving)
        .await
        .expect("answering the prompt lets the calls be handed back");

    (result, false)
}

fn both_calls_lost() -> Vec<(&'static str, Result<String, String>)> {
    vec![
        (
            "call_1",
            Err(
                "Tool 'my_tool' was not executed: JP could not complete the call. You may retry \
                 it."
                .to_owned(),
            ),
        ),
        (
            "call_2",
            Err(
                "Tool 'lost_tool' was not executed: JP could not complete the call. You may retry \
                 it."
                .to_owned(),
            ),
        ),
    ]
}

fn responses(result: &ExecutionResult) -> Vec<(&str, Result<String, String>)> {
    result
        .reviews
        .iter()
        .map(|(id, review)| (id.as_str(), review.response.result.clone()))
        .collect()
}

#[tokio::test]
async fn a_lost_connection_closes_an_open_prompt() {
    let (answer, answers) = std::sync::mpsc::channel();
    let prompts = Arc::new(HeldPromptBackend::closing(answers));

    let (result, unanswered) =
        lose_the_connection_with_a_prompt_open(Arc::clone(&prompts), answer).await;

    assert!(
        unanswered,
        "the approval prompt was left open for the user to answer"
    );
    assert_eq!(result.outcome, ExecutionOutcome::ConnectionLost);
    assert_eq!(responses(&result), both_calls_lost());
    assert_eq!(prompts.shown.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A prompt that does not act on the close, as an external editor opened from
/// one does not, must return before `finish` completes so the prompt does not
/// remain on screen after the batch ends, and any late approval is ignored.
#[tokio::test]
async fn a_lost_connection_waits_for_an_open_prompt_that_cannot_be_closed() {
    let (answer, answers) = std::sync::mpsc::channel();
    let prompts = Arc::new(HeldPromptBackend::new(answers));

    let (result, unanswered) =
        lose_the_connection_with_a_prompt_open(Arc::clone(&prompts), answer).await;

    assert!(
        !unanswered,
        "the calls were handed back while the approval prompt was still open"
    );
    assert_eq!(result.outcome, ExecutionOutcome::ConnectionLost);
    assert_eq!(
        responses(&result),
        both_calls_lost(),
        "approving the call after the connection was lost does not run it"
    );
    assert_eq!(prompts.shown.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn a_runtime_shuts_down_while_an_approval_prompt_is_open() {
    let (answer, answers) = std::sync::mpsc::channel();
    let prompts = Arc::new(HeldPromptBackend::new(answers));
    let source = TestExecutorSource::new().with_executor("my_tool", |request| {
        Box::new(
            MockExecutor::completed(&request.id, &request.name, "ran").with_permission_info(
                PermissionInfo {
                    tool_id: request.id.clone(),
                    state_key: request.id.clone(),
                    tool_name: request.name.clone(),
                    tool_source: ToolSource::Builtin { tool: None },
                    run_mode: RunMode::Ask,
                    arguments: Value::Object(Map::new()),
                },
            ),
        )
    });
    let mut coordinator = ToolCoordinator::new(ask_tools(), Box::new(source));
    let printer = Arc::new(Printer::sink());
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    let mut turn_state = TurnState::default();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let driving = drive(
            &mut coordinator,
            vec![ToolCallRequest {
                id: "call_1".into(),
                name: "my_tool".into(),
                arguments: Map::new(),
            }],
            prompts.clone(),
            Arc::new(MockInquiryBackend::new(HashMap::new())),
            &mut turn_state,
            &mut conv,
            &printer,
        );
        tokio::pin!(driving);

        // Dropped once the prompt is open, the way a shutdown request drops the
        // command it interrupts.
        tokio::select! {
            () = prompts.opened.notified() => {}
            _ = &mut driving => panic!("the call was settled without its approval prompt"),
        }
    });

    // Answers the prompt if the runtime is still shutting down ten seconds from
    // now, and reports that it had to.
    let (ended, has_ended) = std::sync::mpsc::channel::<()>();
    let rescue = std::thread::spawn(move || {
        let waited = has_ended.recv_timeout(Duration::from_secs(10)).is_err();
        answer.send('n').ok();
        waited
    });

    drop(runtime);
    ended.send(()).ok();

    assert!(
        !rescue.join().unwrap(),
        "the runtime waited for the approval prompt to be answered"
    );
}

/// Tools named `name` whose calls an argument formatter describes, and which
/// run without asking.
fn described_tools(name: &str) -> ToolsConfig {
    let partial: jp_config::conversation::tool::PartialToolConfig = serde_json::from_value(json!({
        "source": "builtin", "run": "allow",
        "style": {"parameters": "describe"},
    }))
    .unwrap();
    let mut tools = jp_config::AppConfig::new_test().conversation.tools;
    tools.insert(
        name.into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    tools
}

/// Take `request` to its response twice without draining what was stored in
/// between, the way a restart hands the calls still without a response back to
/// the coordinator before anything is persisted, then drain.
async fn described_twice(
    coordinator: &mut ToolCoordinator,
    request: &ToolCallRequest,
) -> HashMap<String, String> {
    let printer = Arc::new(Printer::sink());
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    for _ in 0..2 {
        drive(
            coordinator,
            vec![request.clone()],
            Arc::new(MockPromptBackend::new()),
            Arc::new(MockInquiryBackend::new(HashMap::new())),
            &mut TurnState::default(),
            &mut conv,
            &printer,
        )
        .await;
    }
    coordinator.drain_rendered_arguments()
}

/// A call's stored description is the one it was last shown with.
///
/// Announced again after a restart, a call replaces its description rather than
/// adding a second copy, which replay would print twice.
#[tokio::test]
async fn announcing_a_call_again_replaces_its_stored_description() {
    let source = TestExecutorSource::new().with_executor("example", |request| {
        Box::new(
            MockExecutor::completed(&request.id, &request.name, "ran").with_formatted("described"),
        )
    });
    let mut coordinator = ToolCoordinator::new(described_tools("example"), Box::new(source));
    let request = ToolCallRequest {
        id: "call-1".into(),
        name: "example".into(),
        arguments: Map::new(),
    };

    let stored = described_twice(&mut coordinator, &request).await;

    assert_eq!(
        stored,
        HashMap::from([("call-1".to_owned(), "described".to_owned())])
    );
}

/// A fanned-out call's description holds each operation's once, in the order
/// the assistant wrote them, however often the call is announced.
#[tokio::test]
async fn a_fanned_out_calls_description_holds_each_operation_once_in_order() {
    let source = TestExecutorSource::new().with_call("example", |request| CallExecutors {
        operations: ["first", "second"]
            .into_iter()
            .enumerate()
            .map(|(op, description)| {
                Box::new(
                    MockExecutor::completed(&request.id, &request.name, "ran")
                        .for_operation(op)
                        .with_formatted(description),
                ) as Box<dyn DynExecutor>
            })
            .collect(),
        fan_out: Some(Arc::new(ScriptedFanOut(ToolCallResponse {
            id: request.id.clone(),
            result: Ok("ran".into()),
        }))),
    });
    let mut coordinator = ToolCoordinator::new(described_tools("example"), Box::new(source));
    let request = ToolCallRequest {
        id: "call-1".into(),
        name: "example".into(),
        arguments: Map::new(),
    };

    let stored = described_twice(&mut coordinator, &request).await;

    assert_eq!(
        stored,
        HashMap::from([("call-1".to_owned(), "first\nsecond".to_owned())])
    );
}

/// A rejected call's error response quotes only the last 200 characters of the
/// argument text, starting on a UTF-8 character boundary.
#[test]
fn a_rejected_calls_response_quotes_only_the_end_of_long_arguments() {
    let call = InvalidToolCall {
        id: "call_1".into(),
        name: "fs_create_file".into(),
        arguments_json: concat!(
            // 100 characters that are not quoted back...
            "0123456789012345678901234567890123456789",
            "0123456789012345678901234567890123456789",
            "01234567890123456789",
            // ...and the 200 that are.
            "é123456789012345678901234567890123456789",
            "0123456789012345678901234567890123456789",
            "0123456789012345678901234567890123456789",
            "0123456789012345678901234567890123456789",
            "0123456789012345678901234567890123456789",
        )
        .into(),
        reason: InvalidArguments::Malformed("trailing characters at line 1 column 101".into()),
        metadata: serde_json::Map::new(),
    };

    assert_eq!(
        ToolCoordinator::invalid_arguments(&call),
        ToolCallResponse {
            id: "call_1".into(),
            result: Err(concat!(
                "Tool 'fs_create_file' was not run: the arguments are not valid JSON (trailing ",
                "characters at line 1 column 101). Call it again with its arguments as one \
                 complete ",
                "JSON object.\n\nThe arguments received were 301 bytes long and ended with:\n",
                "é123456789012345678901234567890123456789",
                "0123456789012345678901234567890123456789",
                "0123456789012345678901234567890123456789",
                "0123456789012345678901234567890123456789",
                "0123456789012345678901234567890123456789",
            )
            .into()),
        }
    );
}

#[test]
fn test_permission_decision_cache_is_isolated_from_answers() {
    let mut coordinator = ToolCoordinator::new(
        jp_config::AppConfig::new_test().conversation.tools,
        empty_executor_source(),
    );
    let mut turn_state = TurnState::default();

    let info = PermissionInfo {
        tool_id: "call_1".into(),
        state_key: "call_1".into(),
        tool_name: "my_tool".into(),
        tool_source: ToolSource::Builtin { tool: None },
        run_mode: RunMode::Ask,
        arguments: Value::Null,
    };

    // Persisting a "run" decision lands only in the permission cache.
    coordinator
        .apply_permission_result(
            Ok(PermissionResult::Run {
                arguments: Value::Null,
                persist: true,
            }),
            &info,
            &mut turn_state,
            &MockExecutor::completed("call_1", "my_tool", "ok"),
        )
        .expect("a run decision approves the call");

    assert_eq!(turn_state.remembered_permission("my_tool"), Some(true));
    assert!(
        turn_state.tools["my_tool"].answers.is_empty(),
        "a permission decision must not leak into the tool-answer cache"
    );

    // A later call for the same tool reuses the decision without prompting.
    let executor = MockExecutor::completed("call_2", "my_tool", "ok").with_permission_info(info);
    let decision = coordinator.decide_permission(&executor, true, &turn_state);
    assert!(
        matches!(decision, PermissionDecision::Approved),
        "a remembered `y` decision approves without prompting"
    );
}

#[test]
fn test_cancellation_reason_mapping() {
    // `InquiryError::Cancelled` is a user-initiated cancellation; every other
    // variant is a genuine backend failure.
    assert_eq!(
        ToolCoordinator::cancellation_reason(&InquiryError::Cancelled),
        CancellationReason::User
    );
    assert_eq!(
        ToolCoordinator::cancellation_reason(&InquiryError::MissingStructuredData),
        CancellationReason::BackendError
    );
    assert_eq!(
        ToolCoordinator::cancellation_reason(&InquiryError::AnswerExtraction {
            reason: "nope".into()
        }),
        CancellationReason::BackendError
    );
    assert_eq!(
        ToolCoordinator::cancellation_reason(&InquiryError::Other("boom".into())),
        CancellationReason::BackendError
    );
}

#[test]
fn test_prompt_cancellation_reason_mapping() {
    // Esc/Ctrl-C/EOF at the prompt is a user cancellation; any other prompt
    // failure (I/O, no TTY, writer errors) is a backend error.
    assert_eq!(
        ToolCoordinator::prompt_cancellation_reason(&Error::Inquire(
            InquireError::OperationCanceled
        )),
        CancellationReason::User
    );
    assert_eq!(
        ToolCoordinator::prompt_cancellation_reason(&Error::Inquire(
            InquireError::OperationInterrupted
        )),
        CancellationReason::User
    );
    assert_eq!(
        ToolCoordinator::prompt_cancellation_reason(&Error::Inquire(InquireError::NotTTY)),
        CancellationReason::BackendError
    );
    assert_eq!(
        ToolCoordinator::prompt_cancellation_reason(&Error::Fmt(std::fmt::Error)),
        CancellationReason::BackendError
    );
}

#[test]
fn a_custom_style_shows_the_key_the_assistant_called() {
    // A `source` that names an implementation (`local.fs_list_files` under the
    // key `ls`) changes the name the tool runs under, but the header the user
    // reads stays the name the assistant called.
    use jp_config::conversation::tool::CommandConfigOrString;

    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Local {
                tool: Some("fs_list_files".to_owned()),
            }),
            style: Some(PartialDisplayStyleConfig {
                parameters: Some(ParametersStyle::Custom(CommandConfigOrString::String(
                    "echo {{tool.name}}".to_owned(),
                ))),
                ..Default::default()
            }),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");

    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("ls".to_owned(), tool_config);

    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let tool_renderer = ToolRenderer::new(
        ErrChannel::new(printer.clone()),
        jp_config::AppConfig::new_test().style,
    );

    // The execution service ran the formatter and reported what it printed;
    // nothing here shells out to produce this.
    let content = tool_renderer.render_custom_result("ls", "fs_list_files".into());

    assert_eq!(content.as_deref(), Some("fs_list_files"));

    printer.flush();
    assert_eq!(
        strip_ansi(&stderr.lock()),
        "Calling tool ls\n\nfs_list_files\n"
    );
}

#[tokio::test]
async fn remembered_denial_does_not_run_http_argument_formatter() {
    let root = Utf8TempDir::new().unwrap();
    let mut config = AppConfig::new_test();
    let partial = serde_json::from_value(json!({
        "source":"builtin", "run":"ask", "format":"allow",
        "style":{"parameters":{"program":"formatter", "args":[], "shell":false}}
    }))
    .unwrap();
    let runner = Arc::new(MockProcessRunner::never_called());
    config.conversation.tools.insert(
        "example".into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    let definitions = vec![ToolDefinition {
        name: "example".into(),
        docs: ToolDocs::default(),
        parameters: json!({"type":"object","properties":{}}),
    }];
    let (source, owner) = TerminalExecutorSource::start(
        BuiltinExecutors::new(),
        runner.clone(),
        &definitions,
        &config.conversation.tools,
        Arc::new(ApprovalStore::default()),
        InvocationContext::default(),
        &Client::default(),
        root.path().to_owned(),
    )
    .await
    .unwrap();
    let mut coordinator = ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source));
    let printer = Arc::new(Printer::sink());
    let mut state = TurnState::default();
    state.remember_permission("example", false);
    let (_workspace, lock) = test_lock();
    let result = drive(
        &mut coordinator,
        vec![ToolCallRequest {
            id: "call-1".into(),
            name: "example".into(),
            arguments: Map::new(),
        }],
        Arc::new(MockPromptBackend::new()),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut state,
        &mut lock.as_mut(),
        &printer,
    )
    .await;
    let response = result.reviews["call-1"].response.clone();
    assert_eq!(response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("Tool skipped by user (remembered).".into()),
    });
    assert_eq!(
        runner.calls(),
        vec![],
        "a call the user already denied must not run its formatter"
    );
    coordinator
        .acknowledge_reviews(vec![Review::unchanged(response)])
        .await
        .unwrap();
    owner.shutdown().await.unwrap();
}

/// An argument formatter that describes the call whose argument is `first` at
/// once, and holds any other call's description until it is told to stop.
struct StallingFormatter {
    /// Told when a held description starts.
    started: Arc<Notify>,

    /// Told when a held description is stopped.
    stopped: Arc<Notify>,
}

impl ProcessRunner for StallingFormatter {
    fn execute(&self, spec: &ProcessSpec, watch: &Watch) -> io::Result<Finished> {
        let described = |stdout: &str, ended| Finished {
            output: ProcessOutput {
                stdout: stdout.to_owned(),
                stderr: String::new(),
                status: ExitCode::success(),
            },
            ended,
        };
        if spec.args == ["first"] {
            return Ok(described("first", Ended::Exited));
        }

        self.started.notify_one();
        // Long enough that a test which has to wait it out fails its own
        // timeout first.
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if watch
                .cancellation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                self.stopped.notify_one();
                return Ok(described("", Ended::Cancelled));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(described("second", Ended::Exited))
    }
}

/// A "no" remembered while a later call's formatter is still describing it
/// stops that formatter, and the later call's recorded skip is acknowledged
/// without waiting for the formatter to finish on its own.
#[tokio::test]
async fn a_remembered_no_stops_a_later_calls_formatter() {
    let root = Utf8TempDir::new().unwrap();
    let mut config = AppConfig::new_test();
    let partial = serde_json::from_value(json!({
        "source": "builtin", "run": "ask", "format": "allow",
        "style": {"parameters": {
            "program": "formatter", "args": ["{{tool.arguments.n}}"], "shell": false,
        }},
    }))
    .unwrap();
    config.conversation.tools.insert(
        "example".into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    let definitions = vec![ToolDefinition {
        name: "example".into(),
        docs: ToolDocs::default(),
        parameters: json!({"type":"object","properties":{"n":{"type":"string"}}}),
    }];
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(Notify::new());
    let (source, owner) = TerminalExecutorSource::start(
        BuiltinExecutors::new(),
        Arc::new(StallingFormatter {
            started: Arc::clone(&started),
            stopped: Arc::clone(&stopped),
        }),
        &definitions,
        &config.conversation.tools,
        Arc::new(ApprovalStore::default()),
        InvocationContext::default(),
        &Client::default(),
        root.path().to_owned(),
    )
    .await
    .unwrap();
    let mut coordinator = ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source));

    // The first call's prompt is answered only once the second call's
    // formatter is running, so the "no" lands while it is.
    let (answer, answers) = std::sync::mpsc::channel();
    tokio::spawn(async move {
        started.notified().await;
        answer.send('N').unwrap();
    });
    let requests = ["first", "second"]
        .into_iter()
        .enumerate()
        .map(|(index, n)| ToolCallRequest {
            id: format!("call-{index}"),
            name: "example".into(),
            arguments: json!({"n": n}).as_object().unwrap().clone(),
        })
        .collect();
    let printer = Arc::new(Printer::sink());
    let (_workspace, lock) = test_lock();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        drive(
            &mut coordinator,
            requests,
            Arc::new(HeldPromptBackend::new(answers)),
            Arc::new(MockInquiryBackend::new(HashMap::new())),
            &mut TurnState::default(),
            &mut lock.as_mut(),
            &printer,
        ),
    )
    .await
    .expect("the calls were never settled");

    let responses: Vec<_> = result
        .reviews
        .values()
        .map(|review| review.response.clone())
        .collect();
    assert_eq!(responses, vec![
        ToolCallResponse {
            id: "call-0".into(),
            result: Ok("Tool skipped by user.".into()),
        },
        ToolCallResponse {
            id: "call-1".into(),
            result: Ok("Tool skipped by user (remembered).".into()),
        },
    ]);

    tokio::time::timeout(
        Duration::from_secs(10),
        coordinator.acknowledge_reviews(result.reviews.into_values().collect()),
    )
    .await
    .expect("acknowledging waited for the formatter")
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), stopped.notified())
        .await
        .expect("the second call's formatter was never stopped");
    owner.shutdown().await.unwrap();
}

/// Take one unattended call to `example` to its response, where the formatter
/// asks the tool's `confirm` question and describes the call with the answer.
///
/// The configuration routes the question to the assistant, which answers from
/// `answers`, keyed by inquiry id.
/// Returns the call's response, what was persisted for its description, and the
/// inquiry responses the conversation recorded.
async fn decide_with_assistant(
    answers: HashMap<String, Value>,
) -> (ToolCallResponse, Option<String>, Vec<InquiryResponse>) {
    let partial: jp_config::conversation::tool::PartialToolConfig = serde_json::from_value(json!({
        "source": "builtin", "run": "allow",
        "questions": {"confirm": {"target": "assistant"}},
        "style": {"parameters": "describe"},
    }))
    .unwrap();
    let mut tools = jp_config::AppConfig::new_test().conversation.tools;
    tools.insert(
        "example".into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    let source = TestExecutorSource::new().with_executor("example", |request| {
        Box::new(AskingFormatter::new(request.id, request.name, false))
    });
    let mut coordinator = ToolCoordinator::new(tools, Box::new(source));
    let request = ToolCallRequest {
        id: "call-1".into(),
        name: "example".into(),
        arguments: Map::new(),
    };

    // The assistant is asked from the conversation as it stands, so the turn
    // holding the call has to exist.
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    conv.update_events(|events| {
        events.start_turn(ChatRequest::from("Run it."));
        events
            .current_turn_mut()
            .add_tool_call_request(request.clone())
            .build()
            .unwrap();
    });

    let printer = Arc::new(Printer::sink());
    let result = drive(
        &mut coordinator,
        vec![request],
        Arc::new(MockPromptBackend::new()),
        Arc::new(MockInquiryBackend::new(answers)),
        &mut TurnState::default(),
        &mut conv,
        &printer,
    )
    .await;
    let inquiries = conv
        .events()
        .iter()
        .filter_map(|event| event.as_inquiry_response())
        .cloned()
        .collect();
    let described = coordinator.drain_rendered_arguments().remove("call-1");

    let response = result.reviews["call-1"].response.clone();
    (response, described, inquiries)
}

/// The assistant answers the formatter's question before the call is decided,
/// so the call is shown, and recorded, as the formatter describes it with the
/// answer.
#[tokio::test]
async fn the_assistant_answers_a_formatters_question_before_the_call_is_decided() {
    let (response, described, inquiries) = decide_with_assistant(HashMap::from([(
        "call-1.confirm.1".to_owned(),
        json!(true),
    )]))
    .await;

    assert_eq!(response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("ran".into()),
    });
    assert_eq!(described.as_deref(), Some("confirm = true"));
    assert_eq!(inquiries, vec![InquiryResponse::answered(
        InquiryId::new("call-1.confirm.1".to_owned()),
        json!(true),
    )]);
}

/// An assistant that cannot answer the formatter's question settles the call
/// there, with a response telling the model why, and nothing runs.
#[tokio::test]
async fn an_unanswered_formatter_question_settles_the_call() {
    let (response, described, inquiries) = decide_with_assistant(HashMap::new()).await;

    assert_eq!(described, None);
    assert_eq!(response, ToolCallResponse {
        id: "call-1".into(),
        result: Err(
            "The tool 'example' asked a follow-up question (\"Continue?\") that was routed to a \
             secondary assistant for resolution, but the secondary assistant failed to provide a \
             valid answer. Error: No mock answer for inquiry: call-1.confirm.1. You may retry the \
             tool call or end the turn."
                .into()
        ),
    });
    assert_eq!(inquiries, vec![InquiryResponse::Cancelled {
        id: InquiryId::new("call-1.confirm.1".to_owned()),
        reason: CancellationReason::BackendError,
    }]);
}

/// A prompt backend whose inline selects wait for the test to answer them, and
/// that fails the test if anything else is asked.
struct HeldPromptBackend {
    answers: std::sync::Mutex<std::sync::mpsc::Receiver<char>>,

    /// Whether `inline_select` exits when `jp_inquire::close_requested()`
    /// fires.
    closes: bool,

    opened: Arc<Notify>,
    shown: std::sync::atomic::AtomicUsize,
}

impl HeldPromptBackend {
    fn new(answers: std::sync::mpsc::Receiver<char>) -> Self {
        Self {
            answers: std::sync::Mutex::new(answers),
            closes: false,
            opened: Arc::new(Notify::new()),
            shown: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn closing(answers: std::sync::mpsc::Receiver<char>) -> Self {
        Self {
            closes: true,
            ..Self::new(answers)
        }
    }
}

impl PromptBackend for HeldPromptBackend {
    fn inline_select(
        &self,
        _message: &str,
        _options: Vec<jp_inquire::InlineOption>,
        _default: Option<char>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<char, InquireError> {
        self.shown.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.opened.notify_one();

        let answers = self.answers.lock().unwrap();
        loop {
            match answers.recv_timeout(Duration::from_millis(5)) {
                Ok(answer) => return Ok(answer),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(InquireError::OperationCanceled);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if self.closes && jp_inquire::close_requested() {
                        return Err(InquireError::OperationInterrupted);
                    }
                }
            }
        }
    }

    fn inline_reply(
        &self,
        message: &str,
        _initial_text: &str,
        _edit_mode: ReplyEditMode,
        _editor_escape: bool,
        _help: Option<&str>,
        _output: Box<dyn std::io::Write + Send>,
    ) -> Result<ReplyOutcome, InquireError> {
        panic!("unexpected prompt: {message}")
    }

    fn select(
        &self,
        message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<usize, InquireError> {
        panic!("unexpected prompt: {message}")
    }

    fn password(
        &self,
        message: &str,
        _writer: &mut dyn std::io::Write,
    ) -> Result<String, InquireError> {
        panic!("unexpected prompt: {message}")
    }
}

/// An executor standing in for the execution service, whose argument formatter
/// asks the tool's `confirm` question and then describes the call as `confirm =
/// <answer>`; running answers `ran`.
struct AskingFormatter {
    tool_id: String,
    tool_name: String,

    /// Whether the call asks before it runs.
    asks: bool,

    /// The answer the formatter was given, once it has one.
    answer: std::sync::Mutex<Option<Value>>,
}

impl AskingFormatter {
    fn new(tool_id: String, tool_name: String, asks: bool) -> Self {
        Self {
            tool_id,
            tool_name,
            asks,
            answer: std::sync::Mutex::new(None),
        }
    }
}

impl Executor for AskingFormatter {
    fn formatted_arguments(&self) -> Option<String> {
        let answer = self.answer.lock().unwrap();
        answer.as_ref().map(|answer| format!("confirm = {answer}"))
    }
    fn tool_id(&self) -> &str {
        &self.tool_id
    }
    fn tool_name(&self) -> &str {
        &self.tool_name
    }
    fn arguments(&self) -> Map<String, Value> {
        Map::new()
    }
    fn permission_info(&self) -> Option<PermissionInfo> {
        self.asks.then(|| PermissionInfo {
            tool_id: self.tool_id.clone(),
            state_key: self.tool_id.clone(),
            tool_name: self.tool_name.clone(),
            tool_source: ToolSource::Builtin { tool: None },
            run_mode: RunMode::Ask,
            arguments: Value::Object(Map::new()),
        })
    }
    fn set_arguments(&self, _args: Value) {}
    async fn prepare(
        &self,
        _render_arguments: bool,
        _cancellation: CancellationToken,
    ) -> ExecutorResult {
        ExecutorResult::NeedsInput {
            question: Question::boolean("confirm", "Continue?").unwrap(),
            source: InquirySource::tool(&self.tool_name),
            accumulated_answers: IndexMap::new(),
        }
    }
    async fn execute(
        &self,
        answers: &IndexMap<String, Value>,
        _cancellation_token: CancellationToken,
        _stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        let mut answer = self.answer.lock().unwrap();
        // The formatter's question was answered, so it describes the call.
        if answer.is_none() {
            *answer = answers.get("confirm").cloned();
            return ExecutorResult::AwaitingAdmission;
        }
        ExecutorResult::Completed(ToolCallResponse {
            id: self.tool_id.clone(),
            result: Ok("ran".into()),
        })
    }
}

/// An assistant that never answers, and keeps the token each question was asked
/// under.
#[derive(Default)]
struct SilentAssistant {
    asked: std::sync::Mutex<Vec<CancellationToken>>,
}

impl InquiryBackend for SilentAssistant {
    async fn inquire(
        &self,
        _events: ConversationStream,
        _inquiry_id: &str,
        _tool_name: &str,
        _question: &Question,
        cancellation_token: CancellationToken,
    ) -> Result<Value, InquiryError> {
        self.asked.lock().unwrap().push(cancellation_token.clone());
        cancellation_token.cancelled().await;
        Err(InquiryError::Cancelled)
    }
}

/// Two calls to `example`, where the second call's formatter asks `confirm` of
/// `target` while the first call's approval prompt is open, and the user
/// answers that prompt with "no, for the rest of the turn".
///
/// Returns the responses, the inquiry responses recorded, what reached the
/// terminal, and the assistant the questions went to.
#[expect(
    clippy::too_many_lines,
    reason = "Keep the setup, the ordered steps, and what is read back in one scenario"
)]
async fn a_remembered_no_while_a_later_call_asks(
    target: &str,
) -> (
    IndexMap<String, Review>,
    Vec<InquiryResponse>,
    String,
    Arc<SilentAssistant>,
) {
    let partial: jp_config::conversation::tool::PartialToolConfig = serde_json::from_value(json!({
        "source": "builtin",
        "run": "ask",
        "questions": {"confirm": {"target": target}},
        "style": {
            "parameters": "function_call",
            "inline_results": "off",
            "results_file_link": "off",
        },
    }))
    .unwrap();
    let mut tools = jp_config::AppConfig::new_test().conversation.tools;
    tools.insert(
        "example".into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    let source = TestExecutorSource::new().with_executor("example", |request| {
        if request.id == "call-1" {
            return Box::new(
                MockExecutor::completed(&request.id, &request.name, "ran")
                    .with_arguments(request.arguments.clone())
                    .with_permission_info(PermissionInfo {
                        tool_id: request.id.clone(),
                        state_key: request.id.clone(),
                        tool_name: request.name.clone(),
                        tool_source: ToolSource::Builtin { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(request.arguments),
                    }),
            );
        }
        Box::new(AskingFormatter::new(request.id, request.name, true))
    });
    let mut coordinator = ToolCoordinator::new(tools, Box::new(source));
    let requests: Vec<ToolCallRequest> = ["call-1", "call-2"]
        .into_iter()
        .enumerate()
        .map(|(n, id)| ToolCallRequest {
            id: id.into(),
            name: "example".into(),
            arguments: json!({"n": n}).as_object().unwrap().clone(),
        })
        .collect();

    // The assistant is asked from the conversation as it stands, so the turn
    // holding the calls has to exist.
    let (_workspace, lock) = test_lock();
    let mut conv = lock.as_mut();
    conv.update_events(|events| {
        events.start_turn(ChatRequest::from("Run them."));
        let mut turn = events.current_turn_mut();
        for request in &requests {
            turn = turn.add_tool_call_request(request.clone());
        }
        turn.build().unwrap();
    });

    let (answer, answers) = std::sync::mpsc::channel();
    let prompts: Arc<dyn PromptBackend> = Arc::new(HeldPromptBackend::new(answers));
    let assistant = Arc::new(SilentAssistant::default());
    let inquiry_backend: Arc<dyn DynInquiryBackend> = assistant.clone();
    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let style = jp_config::AppConfig::new_test().style;
    let mut renderer = ToolRenderer::new(ErrChannel::new(printer.clone()), style.clone());
    let prompter = Arc::new(ToolPrompter::with_prompt_backend(
        printer.clone(),
        None,
        Arc::clone(&prompts),
        ReplyEditMode::Emacs,
    ));
    let mut turn_state = TurnState::default();
    let mut host = Host {
        prompter: &prompter,
        inquiry_backend: &inquiry_backend,
        conv: &mut conv,
        turn_state: &mut turn_state,
        renderer: &mut renderer,
        printer: &printer,
        interactive: true,
    };
    for request in requests {
        coordinator.submit(request, &mut host);
    }

    // The second call's question is routed while the first call's approval
    // prompt waits for its answer.
    let asked = |conv: &ConversationMut| {
        conv.events().iter().any(|event| {
            event
                .as_inquiry_request()
                .is_some_and(|request| request.id.as_str() == "call-2.confirm.1")
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !asked(host.conv) {
            let event = coordinator.next_event().await;
            coordinator.handle(event, &mut host);
        }
        // A question routed to the assistant is only in flight once the
        // assistant has it.
        while target == "assistant" && assistant.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the second call's question was never asked");
    answer.send('N').unwrap();

    let router = detached_router();
    let mut turn_coordinator = TurnCoordinator::new(printer.clone(), style, None, None, None);
    let mut interrupt_ui = InterruptUi {
        turn_coordinator: &mut turn_coordinator,
        printer: &printer,
        backend: prompts.as_ref(),
        editor: None,
        edit_mode: ReplyEditMode::default(),
        reply_draft: ReplyDraft::none(),
    };
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        coordinator.finish(
            &mut host,
            &router,
            &mut interrupt_ui,
            &mut TurnInterrupts::none(),
        ),
    )
    .await
    .expect("the calls were never settled");

    let inquiries = conv
        .events()
        .iter()
        .filter_map(|event| event.as_inquiry_response())
        .cloned()
        .collect();
    printer.flush();
    let terminal = strip_ansi(&stderr.lock());
    (result.reviews, inquiries, terminal, assistant)
}

/// A question the second call's formatter put to the user is withdrawn when a
/// remembered "no" skips that call: it is never shown, and nothing of the call
/// reaches the screen.
#[tokio::test]
async fn a_remembered_no_withdraws_a_later_calls_question_to_the_user() {
    let (reviews, inquiries, terminal, _) = a_remembered_no_while_a_later_call_asks("user").await;

    assert_eq!(
        reviews["call-1"].response.result,
        Ok("Tool skipped by user.".into())
    );
    assert_eq!(
        reviews["call-2"].response.result,
        Ok("Tool skipped by user (remembered).".into())
    );
    assert_eq!(inquiries, vec![InquiryResponse::Cancelled {
        id: InquiryId::new("call-2.confirm.1"),
        reason: CancellationReason::Withdrawn,
    }]);
    assert_eq!(terminal, "Calling tool example(n: 0)\n");
}

/// A question the second call's formatter put to the assistant is withdrawn
/// when a remembered "no" skips that call: the request is cancelled, and
/// recorded as withdrawn rather than as a failure.
#[tokio::test]
async fn a_remembered_no_withdraws_a_later_calls_question_to_the_assistant() {
    let (reviews, inquiries, terminal, assistant) =
        a_remembered_no_while_a_later_call_asks("assistant").await;

    assert_eq!(
        reviews["call-2"].response.result,
        Ok("Tool skipped by user (remembered).".into())
    );
    assert_eq!(inquiries, vec![InquiryResponse::Cancelled {
        id: InquiryId::new("call-2.confirm.1"),
        reason: CancellationReason::Withdrawn,
    }]);
    let asked = assistant.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].is_cancelled(),
        "the assistant's request was not cancelled"
    );
    assert_eq!(terminal, "Calling tool example(n: 0)\n");
}

fn sized_tools(result: ResultMode, size_threshold: &str) -> ToolsConfig {
    sized_tools_with_style(result, size_threshold, PartialDisplayStyleConfig {
        parameters: Some(ParametersStyle::FunctionCall),
        inline_results: Some(jp_config::conversation::tool::style::InlineResults::Off),
        results_file_link: Some(jp_config::conversation::tool::style::LinkStyle::Off),
        ..Default::default()
    })
}

fn sized_tools_with_style(
    result: ResultMode,
    size_threshold: &str,
    style: PartialDisplayStyleConfig,
) -> ToolsConfig {
    let tool_config = ToolConfig::from_partial(
        jp_config::conversation::tool::PartialToolConfig {
            source: Some(ToolSource::Builtin { tool: None }),
            run: Some(RunMode::Allow),
            result: Some(result),
            size_threshold: Some(size_threshold.parse().unwrap()),
            style: Some(style),
            ..Default::default()
        },
        vec![],
    )
    .expect("valid tool config");
    let mut tools_config = jp_config::AppConfig::new_test().conversation.tools;
    tools_config.insert("big_tool".to_string(), tool_config);
    tools_config
}

async fn drive_big_tool(
    mut coordinator: ToolCoordinator,
    prompts: MockPromptBackend,
) -> (ExecutionResult, String) {
    let (printer, _stdout, stderr) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut turn_state = TurnState::default();
    let (_workspace, lock) = test_lock();

    let result = drive(
        &mut coordinator,
        vec![ToolCallRequest {
            id: "call_1".into(),
            name: "big_tool".into(),
            arguments: Map::new(),
        }],
        Arc::new(prompts),
        Arc::new(MockInquiryBackend::new(HashMap::new())),
        &mut turn_state,
        &mut lock.as_mut(),
        &printer,
    )
    .await;

    printer.flush();
    let stderr = strip_ansi(&stderr.lock());
    (result, stderr)
}

fn big_tool_returning(output: String) -> TestExecutorSource {
    TestExecutorSource::new().with_executor("big_tool", move |request| {
        Box::new(MockExecutor::completed(&request.id, &request.name, &output))
    })
}

/// Verify truncation applies on the default unreviewed (`result = "allow"`)
/// path.
#[tokio::test]
async fn an_oversized_unreviewed_result_is_truncated_to_the_tools_threshold() {
    let coordinator = ToolCoordinator::new(
        sized_tools(ResultMode::Allow, "1KB"),
        Box::new(big_tool_returning("a".repeat(5000))),
    );

    let (result, stderr) = drive_big_tool(coordinator, MockPromptBackend::new()).await;

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    let review = &result.reviews["call_1"];
    assert_eq!(
        review.response.result,
        Ok(format!("{}{marker}", "a".repeat(1024 - marker.len())))
    );
    assert!(review.edited, "the caller must receive the truncated text");
    assert_eq!(
        stderr,
        "Calling tool big_tool\nbig_tool: sent 1.0 KB of 4.8 KB to the assistant \
         (size_threshold)\n"
    );
}

/// User-edited responses under `result = "edit"` are subject to the same
/// `size_threshold`.
#[tokio::test]
async fn an_oversized_edited_result_is_truncated_to_the_tools_threshold() {
    let coordinator = ToolCoordinator::new(
        sized_tools(ResultMode::Edit, "1KB"),
        Box::new(big_tool_returning("short".to_owned())),
    );
    let prompts =
        MockPromptBackend::new().with_reply_outcomes([ReplyOutcome::Submit("b".repeat(5000))]);

    let (result, stderr) = drive_big_tool(coordinator, prompts).await;

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    assert_eq!(
        result.reviews["call_1"].response.result,
        Ok(format!("{}{marker}", "b".repeat(1024 - marker.len())))
    );
    assert_eq!(
        stderr,
        "Calling tool big_tool\nbig_tool: sent 1.0 KB of 4.8 KB to the assistant \
         (size_threshold)\n"
    );
}

#[tokio::test]
async fn a_result_within_the_threshold_is_delivered_whole() {
    let coordinator = ToolCoordinator::new(
        sized_tools(ResultMode::Allow, "1KB"),
        Box::new(big_tool_returning("a".repeat(1024))),
    );

    let (result, stderr) = drive_big_tool(coordinator, MockPromptBackend::new()).await;

    let review = &result.reviews["call_1"];
    assert_eq!(review.response.result, Ok("a".repeat(1024)));
    assert!(!review.edited);
    assert_eq!(stderr, "Calling tool big_tool\n");
}

/// `size_threshold = "unlimited"` disables JP's limit, not the provider's
/// ceiling.
#[tokio::test]
async fn an_unlimited_tool_is_held_to_the_providers_ceiling() {
    let mut coordinator = ToolCoordinator::new(
        sized_tools(ResultMode::Allow, "unlimited"),
        Box::new(big_tool_returning("a".repeat(5000))),
    );
    coordinator.set_response_ceiling(Some(ByteSize::from_bytes(2048)));

    let (result, stderr) = drive_big_tool(coordinator, MockPromptBackend::new()).await;

    let marker = "\n... [truncated, 4.8 KB → 2.0 KB]";
    assert_eq!(
        result.reviews["call_1"].response.result,
        Ok(format!("{}{marker}", "a".repeat(2048 - marker.len())))
    );
    assert_eq!(
        stderr,
        "Calling tool big_tool\nbig_tool: sent 2.0 KB of 4.8 KB to the assistant (provider \
         limit)\n"
    );
}

/// A hidden tool renders no chrome, so its truncation prints no notice either,
/// while the assistant still receives the truncated response.
#[tokio::test]
async fn a_hidden_tools_truncation_prints_no_notice() {
    let coordinator = ToolCoordinator::new(
        sized_tools_with_style(ResultMode::Allow, "1KB", PartialDisplayStyleConfig {
            hidden: Some(true),
            ..Default::default()
        }),
        Box::new(big_tool_returning("a".repeat(5000))),
    );

    let (result, stderr) = drive_big_tool(coordinator, MockPromptBackend::new()).await;

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    assert_eq!(
        result.reviews["call_1"].response.result,
        Ok(format!("{}{marker}", "a".repeat(1024 - marker.len())))
    );
    assert_eq!(stderr, "");
}

/// A prompter whose inline editor submits `submitted`.
fn prompter_submitting(submitted: &str) -> ToolPrompter {
    ToolPrompter::with_prompt_backend(
        Arc::new(Printer::sink()),
        None,
        Arc::new(
            MockPromptBackend::new()
                .with_reply_outcomes([ReplyOutcome::Submit(submitted.to_owned())]),
        ),
        ReplyEditMode::default(),
    )
}

fn offered() -> ToolCallResponse {
    ToolCallResponse {
        id: "call-1".into(),
        result: Ok("alpha\n\nresource".into()),
    }
}

/// Pressing Enter on the result as offered is not an edit: the execution
/// service keeps delivering the tool's full result, including any content that
/// has no text form.
#[test]
fn submitting_the_offered_result_unchanged_is_not_an_edit() {
    let review =
        ToolCoordinator::handle_edit_result(&prompter_submitting("alpha\n\nresource"), &offered())
            .expect("a submitted edit to give a review");

    assert!(!review.edited);
    assert_eq!(review.response, offered());
}

#[test]
fn submitting_changed_text_replaces_the_result() {
    let review =
        ToolCoordinator::handle_edit_result(&prompter_submitting("alpha only"), &offered())
            .expect("a submitted edit to give a review");

    assert!(review.edited);
    assert_eq!(review.response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("alpha only".into()),
    });
}

/// A prompter answering the result menu with `keys`, whose inline editor
/// returns `replies` in order.
fn prompter_answering(
    keys: impl IntoIterator<Item = char>,
    replies: impl IntoIterator<Item = ReplyOutcome>,
) -> ToolPrompter {
    ToolPrompter::with_prompt_backend(
        Arc::new(Printer::sink()),
        None,
        Arc::new(
            MockPromptBackend::new()
                .with_inline_responses(keys)
                .with_reply_outcomes(replies),
        ),
        ReplyEditMode::default(),
    )
}

#[test]
fn cancelling_a_result_edit_returns_to_the_delivery_menu() {
    // 'e' -> Esc -> back to the menu -> 'n'. Without the menu coming back, the
    // cancelled edit would deliver the result and the 'n' would go unread.
    let prompter = prompter_answering(['e', 'n'], [ReplyOutcome::Cancelled]);

    let review = ToolCoordinator::confirm_result(&prompter, "test_tool", offered());

    assert!(review.edited);
    assert_eq!(review.response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("Result delivery skipped by user.".into()),
    });
}

/// A prompt backend that answers single-key menus as `inquire` does, from a
/// queue in which `None` is Enter: Enter picks the menu's default, and is
/// ignored by a menu without one.
/// Its inline replies are cancelled.
struct KeysWithEnter(std::sync::Mutex<std::collections::VecDeque<Option<char>>>);

impl KeysWithEnter {
    fn new(keys: impl IntoIterator<Item = Option<char>>) -> Self {
        Self(std::sync::Mutex::new(keys.into_iter().collect()))
    }
}

impl PromptBackend for KeysWithEnter {
    fn inline_select(
        &self,
        _message: &str,
        _options: Vec<jp_inquire::InlineOption>,
        default: Option<char>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<char, InquireError> {
        let mut keys = self.0.lock().unwrap();
        loop {
            match keys.pop_front() {
                Some(Some(key)) => return Ok(key),
                Some(None) => {
                    if let Some(default) = default {
                        return Ok(default);
                    }
                }
                None => return Err(InquireError::OperationCanceled),
            }
        }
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
        Ok(ReplyOutcome::Cancelled)
    }

    fn select(
        &self,
        _message: &str,
        _options: Vec<String>,
        _default: Option<usize>,
        _writer: &mut dyn std::io::Write,
    ) -> Result<usize, InquireError> {
        Err(InquireError::OperationCanceled)
    }

    fn password(
        &self,
        _message: &str,
        _writer: &mut dyn std::io::Write,
    ) -> Result<String, InquireError> {
        Err(InquireError::OperationCanceled)
    }
}

#[test]
fn enter_after_a_cancelled_result_edit_does_not_deliver() {
    // A terminal can split `Alt+Enter` into a lone `Esc`, which backs out of
    // the edit, and an `Enter`, which reaches the question asked again. Enter
    // must not pick for the user there: the `n` after it is the answer.
    let prompter = ToolPrompter::with_prompt_backend(
        Arc::new(Printer::sink()),
        None,
        Arc::new(KeysWithEnter::new([Some('e'), None, Some('n')])),
        ReplyEditMode::default(),
    );

    let review = ToolCoordinator::confirm_result(&prompter, "test_tool", offered());

    assert!(review.edited);
    assert_eq!(review.response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("Result delivery skipped by user.".into()),
    });
}

#[test]
fn enter_on_the_first_delivery_question_delivers() {
    let prompter = ToolPrompter::with_prompt_backend(
        Arc::new(Printer::sink()),
        None,
        Arc::new(KeysWithEnter::new([None])),
        ReplyEditMode::default(),
    );

    let review = ToolCoordinator::confirm_result(&prompter, "test_tool", offered());

    assert!(!review.edited);
    assert_eq!(review.response, offered());
}

#[test]
fn esc_on_the_delivery_question_skips_the_delivery() {
    // An empty mock queue reports `OperationCanceled`, which is `Esc`.
    let prompter = prompter_answering([], []);

    let review = ToolCoordinator::confirm_result(&prompter, "test_tool", offered());

    assert!(review.edited);
    assert_eq!(review.response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("Result delivery skipped by user.".into()),
    });
}

#[test]
fn a_result_edit_closed_while_open_cancels_the_delivery() {
    // A closed reply reports a cancel, the same as Esc, so the delivery
    // question is asked again. It is not shown again: `y`, which would deliver
    // the result, is never read. Nobody declined the delivery, so the result
    // is reported as cancelled rather than skipped.
    let closer = PromptCloser::new();
    let prompter = ToolPrompter::with_prompt_backend(
        Arc::new(Printer::sink()),
        None,
        Arc::new(ClosedDuringReply::after(['e', 'y'], &closer)),
        ReplyEditMode::default(),
    );

    let review = closing_on(&closer, || {
        ToolCoordinator::confirm_result(&prompter, "test_tool", offered())
    });

    assert!(review.edited);
    assert_eq!(review.response, ToolCallResponse {
        id: "call-1".into(),
        result: Ok("Result delivery cancelled.".into()),
    });
}

#[test]
fn a_cancelled_result_edit_gives_no_review() {
    let prompter = prompter_answering([], [ReplyOutcome::Cancelled]);

    let review = ToolCoordinator::handle_edit_result(&prompter, &offered());

    assert!(
        review.is_none(),
        "a cancelled edit gives no review: {review:?}"
    );
}
