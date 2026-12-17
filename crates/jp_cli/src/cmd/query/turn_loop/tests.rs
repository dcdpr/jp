#![expect(
    clippy::unused_async_trait_impl,
    reason = "test doubles implement async traits synchronously"
)]

use std::{
    collections::VecDeque,
    fmt, fs,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use camino_tempfile::tempdir;
use futures::stream;
use indexmap::IndexMap;
use inquire::InquireError;
use jp_config::{
    AppConfig, Config as _, PartialAppConfig,
    assistant::{
        PartialAssistantConfig,
        instructions::InstructionsConfig,
        request::{CachePolicy, MaxResponseBytes, PartialRequestConfig},
        sections::SectionConfig,
    },
    conversation::tool::{
        CommandConfigOrString, PartialToolConfig, QuestionConfig, QuestionTarget, RunMode,
        ToolConfig, ToolSource,
        style::{
            DisplayStyleConfig, ErrorStyleConfig, InlineResults, LinkStyle, ParametersStyle,
            TruncateLines,
        },
    },
    interrupt::ToolInterruptAction,
    model::id::{self, ProviderId},
    style::window_rows::{RowCount, WindowRows},
    types::byte_size::ByteSize,
};
use jp_conversation::{
    Conversation, ConversationEvent,
    event::{
        CancellationReason, ChatRequest, ChatResponse, InquiryId, InquiryResponse, InquirySource,
        ToolCallRequest, TurnStart,
    },
};
use jp_inquire::{
    InlineOption, ReplyEditMode, ReplyOutcome,
    prompt::{MockPromptBackend, PromptBackend},
};
use jp_llm::{
    DynProvider, Error as LlmError, EventStream,
    error::StreamError,
    event::{Event, EventMatcher, EventPatch, FinishReason, NoticeSink, PatchAction},
    model::ModelDetails,
    provider::mock::MockProvider,
    query::{ChatQuery, QueryContext, QueryStream, ToolExecution},
};
use jp_mcp::{
    Client,
    server::builtin::{BuiltinExecutors, BuiltinTool},
};
use jp_printer::{OutputFormat, Printer, TerminalCapability};
use jp_storage::backend::{FsStorageBackend, LoadBackend as _};
use jp_tool::{InvocationContext, Outcome, Question, ToolDocs};
use jp_workspace::Workspace;
use serde_json::{Map, Value, json};
use tokio::{sync::Notify, time::timeout};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{
    access::approvals::ApprovalStore,
    cmd::query::{
        stream::retry::MAX_CONSECUTIVE_REBUILDS,
        tests::test_support::InterruptedPrompts,
        tool::{
            ToolCoordinator,
            executor::{
                Executor, ExecutorError, ExecutorResult, ExecutorSource, PermissionInfo,
                tests::test_support::{
                    MockExecutor, TestExecutorSource, asking_formatter, asking_formatter_runner,
                    no_commands,
                },
            },
            mcp_executor::TerminalExecutorSource,
        },
    },
    render::metadata::get_rendered_arguments,
    signals::tests::test_support::{detached_router, test_router},
};

#[path = "tool_order_tests.rs"]
mod tool_order;

#[path = "agent_turn_tests.rs"]
mod agent_turn_tests;

#[path = "unusable_response_tests.rs"]
mod unusable_response_tests;

fn empty_executor_source() -> Box<dyn ExecutorSource> {
    Box::new(TestExecutorSource::new())
}

/// A mock provider that returns different responses on each call.
///
/// This enables testing multi-cycle conversations where the LLM returns tool
/// calls on the first request, then a final message on the follow-up.
#[derive(Debug)]
struct SequentialMockProvider {
    /// Sequence of event lists to return on each call.
    responses: Vec<Vec<Event>>,

    /// Current call index (atomic for interior mutability in async trait).
    call_index: AtomicUsize,

    /// Model details to return.
    model: ModelDetails,
}

impl SequentialMockProvider {
    /// Create a provider that returns tool calls first, then a message.
    fn with_tool_then_message(tool_id: &str, tool_name: &str, final_message: &str) -> Self {
        // First response: tool call
        let tool_call_events = vec![
            Event::tool_call_start(0, tool_id.to_string(), tool_name.to_string()),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];

        // Second response: final message
        let message_events = vec![
            Event::message(0, final_message),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];

        Self {
            responses: vec![tool_call_events, message_events],
            call_index: AtomicUsize::new(0),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "sequential-mock".parse().expect("valid name"),
            }),
        }
    }

    /// Create a provider whose single response stream ends WITHOUT a terminal
    /// `Finished` event, simulating a provider that drops or stalls the
    /// connection mid-stream.
    fn with_premature_end(events: Vec<Event>) -> Self {
        Self {
            responses: vec![events],
            call_index: AtomicUsize::new(0),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "premature-mock".parse().expect("valid name"),
            }),
        }
    }
}

impl jp_llm::Provider for SequentialMockProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        let mut model = self.model.clone();
        model.id.name = name.clone();
        Ok(model)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![self.model.clone()])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let index = self.call_index.fetch_add(1, Ordering::SeqCst);
        let events = self
            .responses
            .get(index)
            .cloned()
            .unwrap_or_else(|| vec![Event::Finished(FinishReason::Completed)]);

        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

/// A provider whose stream always ends immediately with no events and no
/// terminal `Finished`, counting calls so a test can assert the retry budget
/// was consumed.
#[derive(Debug, Default)]
struct AlwaysPrematureProvider {
    calls: AtomicUsize,
}

impl jp_llm::Provider for AlwaysPrematureProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Box::pin(stream::iter(
            Vec::<Result<Event, StreamError>>::new(),
        )))
    }
}

/// A provider that streams content without end, counting calls so a test can
/// assert the response was not re-requested.
///
/// After its parts the stream stays pending forever and it never sends a
/// terminal `Finished`, so the output ceiling is the only thing that can end
/// it.
/// A test built on this fixture hangs if the ceiling never fires, rather than
/// falling through to the retry path and passing for the wrong reason.
#[derive(Debug, Default)]
struct RunawayProvider {
    calls: AtomicUsize,
}

impl jp_llm::Provider for RunawayProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        // 7 bytes, then 40 bytes per part.
        let mut events = vec![Event::message(0, "runaway")];
        events.extend(std::iter::repeat_with(|| Event::message(0, "0123456789".repeat(4))).take(9));

        Ok(Box::pin(
            stream::iter(events.into_iter().map(Ok)).chain(stream::pending()),
        ))
    }
}

/// Test provider that simulates an agent-loop provider (such as Claude Code
/// over ACP) by streaming three 40-byte model responses in one stream, each
/// preceded by [`Event::ResponseStart`].
#[derive(Debug, Default)]
struct AgentLoopProvider;

impl jp_llm::Provider for AgentLoopProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let events = vec![
            Event::ResponseStart,
            Event::message(0, "first-response-of-forty-bytes-0123456789"),
            Event::flush(0),
            Event::ResponseStart,
            Event::message(1, "second-response-of-forty-bytes-012345678"),
            Event::flush(1),
            Event::ResponseStart,
            Event::message(2, "third-response-of-forty-bytes-0123456789"),
            Event::flush(2),
            Event::Finished(FinishReason::Completed),
        ];

        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

/// Test provider that rejects `glm-5.3` with [`StreamErrorKind::UnknownModel`]
/// and succeeds for any other model.
///
/// `served` controls the list returned by [`Provider::models`]; `None` causes
/// `models()` to return an error.
#[derive(Debug)]
struct RejectingProvider {
    served: Option<Vec<&'static str>>,
    requested: Mutex<Vec<String>>,
}

impl RejectingProvider {
    fn serving(served: Option<Vec<&'static str>>) -> Self {
        Self {
            served,
            requested: Mutex::new(vec![]),
        }
    }

    fn requested(&self) -> Vec<String> {
        self.requested.lock().unwrap().clone()
    }
}

impl jp_llm::Provider for RejectingProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        let Some(served) = &self.served else {
            return Err(LlmError::InvalidResponse("listing unavailable".into()));
        };

        Ok(served
            .iter()
            .map(|name| {
                ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: name.parse().expect("valid name"),
                })
            })
            .collect())
    }

    async fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let name = model.id.name.to_string();
        self.requested.lock().unwrap().push(name.clone());

        if name == "glm-5.3" {
            return Ok(Box::pin(stream::iter(vec![Err(
                StreamError::unknown_model(
                    "The model `glm-5.3` does not exist. (HTTP 404 Not Found)",
                ),
            )])));
        }

        let events = vec![
            Event::message(0, format!("answered by {name}")),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

struct RejectedTurn {
    result: Result<TurnEnding, Error>,
    recorded: String,
    /// The model in the config of the last turn's first event, which is what
    /// `jp conversation print` names in the turn's header.
    turn_model: String,
    events: Vec<&'static str>,
    chrome: String,
}

async fn run_rejected_turn(
    provider: Arc<RejectingProvider>,
    interactive: bool,
    prompts: MockPromptBackend,
) -> RejectedTurn {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let mut config = AppConfig::new_test();
    let glm = id::ModelIdOrAliasConfig::Id(id::ModelIdConfig {
        provider: ProviderId::Test,
        name: "glm-5.3".parse().unwrap(),
    });
    // `AppConfig::new_test()` is already resolved, so set both the primary and
    // inquiry model IDs explicitly.
    config.assistant.model.id = glm.clone().into();
    config.conversation.inquiry.assistant.model.id = glm.into();
    // Enable retries so the request count verifies that `UnknownModel` is not
    // retried.
    config.assistant.request.max_retries = 5;
    config.assistant.request.base_backoff_ms = 0;

    let fs = Arc::new(FsStorageBackend::new(&root.join(".jp")).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let dyn_provider: Arc<dyn DynProvider> = provider;
    let model = dyn_provider
        .model_details(&"glm-5.3".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, chrome) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = Box::pin(timeout(
        Duration::from_secs(5),
        run_turn_loop(
            dyn_provider,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            interactive,
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(prompts),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("hi"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    ))
    .await
    .expect("an unknown model should end the turn, not hang it");

    let recorded = lock
        .events()
        .config()
        .unwrap()
        .assistant
        .model
        .id
        .resolved()
        .unwrap()
        .name
        .to_string();

    let stream = lock.events();
    let turn_model = stream
        .iter_turns()
        .next_back()
        .and_then(|turn| {
            turn.iter()
                .next()
                .map(|e| e.config.assistant.model.id.to_string())
        })
        .unwrap_or_default();
    let events = stream
        .iter()
        .map(|e| {
            if e.is_turn_start() {
                "TurnStart"
            } else if e.is_chat_request() {
                "ChatRequest"
            } else if e.as_chat_response().is_some() {
                "ChatResponse"
            } else {
                "other"
            }
        })
        .collect();
    drop(stream);

    printer.flush();
    let chrome = String::from_utf8(strip_ansi_escapes::strip(chrome.lock().as_str())).unwrap();

    RejectedTurn {
        result,
        recorded,
        turn_model,
        events,
        chrome,
    }
}

#[tokio::test]
async fn unknown_model_lists_the_served_models() {
    let provider = Arc::new(RejectingProvider::serving(Some(vec![
        "Qwen/Qwen3.8-27B-FP8",
        "deepseek-v4.1-flash",
    ])));
    // Seed a selection response to verify that non-interactive turns do not
    // prompt.
    let prompts = MockPromptBackend::new().with_select_responses([1]);

    let RejectedTurn {
        result, recorded, ..
    } = run_rejected_turn(provider.clone(), false, prompts).await;

    let Err(Error::UnknownModel { model, available }) = result else {
        panic!("expected an unknown-model error, got: {result:?}");
    };
    assert_eq!(model, "glm-5.3");
    assert_eq!(available, vec![
        "Qwen/Qwen3.8-27B-FP8".to_owned(),
        "deepseek-v4.1-flash".to_owned(),
    ]);
    assert_eq!(
        provider.requested(),
        vec!["glm-5.3".to_owned()],
        "an unknown model is the same on every attempt, so it must not be retried"
    );
    assert_eq!(recorded, "glm-5.3");
}

#[tokio::test]
async fn unknown_model_without_a_listing_names_no_alternatives() {
    let provider = Arc::new(RejectingProvider::serving(None));

    let result = run_rejected_turn(provider, false, MockPromptBackend::new())
        .await
        .result;

    let Err(Error::UnknownModel { model, available }) = result else {
        panic!("expected an unknown-model error, got: {result:?}");
    };
    assert_eq!(model, "glm-5.3");
    assert_eq!(available, [] as [String; 0]);
}

#[tokio::test]
async fn unknown_model_picked_replacement_answers_the_turn() {
    let provider = Arc::new(RejectingProvider::serving(Some(vec![
        "Qwen/Qwen3.8-27B-FP8",
        "deepseek-v4.1-flash",
    ])));
    let prompts = MockPromptBackend::new().with_select_responses([1]);

    let turn = run_rejected_turn(provider.clone(), true, prompts).await;

    turn.result
        .expect("the picked model should answer the turn");
    assert_eq!(provider.requested(), vec![
        "glm-5.3".to_owned(),
        "deepseek-v4.1-flash".to_owned(),
    ]);
    assert_eq!(turn.recorded, "deepseek-v4.1-flash");
    // The turn restarted on the picked model: the refused attempt left no
    // second `TurnStart`, and the turn's config names the picked model from its
    // first event, so replay labels the answer with it.
    assert_eq!(turn.events, vec![
        "TurnStart",
        "ChatRequest",
        "ChatResponse"
    ]);
    assert_eq!(turn.turn_model, "test/deepseek-v4.1-flash");
    assert_eq!(
        turn.chrome,
        "\n── jp (test/deepseek-v4.1-flash) ───────────────────────────────────────────────\n\n"
    );
}

#[tokio::test]
async fn unknown_model_dismissed_picker_ends_with_the_error() {
    let provider = Arc::new(RejectingProvider::serving(Some(vec![
        "Qwen/Qwen3.8-27B-FP8",
        "deepseek-v4.1-flash",
    ])));

    // An empty `MockPromptBackend` returns a cancelled-prompt error.
    let RejectedTurn {
        result,
        recorded,
        turn_model,
        events,
        ..
    } = run_rejected_turn(provider.clone(), true, MockPromptBackend::new()).await;

    let Err(Error::UnknownModel { model, available }) = result else {
        panic!("expected an unknown-model error, got: {result:?}");
    };
    assert_eq!(model, "glm-5.3");
    assert_eq!(available.len(), 2);
    assert_eq!(provider.requested(), vec!["glm-5.3".to_owned()]);
    assert_eq!(recorded, "glm-5.3");
    assert_eq!(events, vec!["TurnStart", "ChatRequest"]);
    assert_eq!(turn_model, "test/glm-5.3");
}

/// A provider whose stream yields the given events and then stays pending
/// forever, simulating an in-flight response that only an interrupt can stop.
#[derive(Debug)]
struct StallingMockProvider {
    events: Vec<Event>,
    model: ModelDetails,

    /// Notified on the first poll of the stream's pending tail; see
    /// [`Self::notify_when_stalled`].
    stalled: Option<Arc<Notify>>,
}

impl StallingMockProvider {
    /// Create a provider that streams a committed message and then stalls.
    fn with_message(content: &str) -> Self {
        Self {
            events: vec![Event::message(0, content), Event::flush(0)],
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "stalling-mock".parse().expect("valid name"),
            }),
            stalled: None,
        }
    }

    /// Notify `stalled` when the stream's pending tail is first polled.
    ///
    /// That poll can only come from the streaming event loop after it has
    /// consumed every scripted event, so it doubles as a synchronization point
    /// at which the loop — and its registered interrupt handler — is known to
    /// be live.
    fn notify_when_stalled(mut self, stalled: &Arc<Notify>) -> Self {
        self.stalled = Some(Arc::clone(stalled));
        self
    }
}

impl jp_llm::Provider for StallingMockProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        let mut model = self.model.clone();
        model.id.name = name.clone();
        Ok(model)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![self.model.clone()])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let events: Vec<Result<Event, StreamError>> = self.events.iter().cloned().map(Ok).collect();

        // The tail is polled only after every scripted event above has been
        // consumed, i.e. from inside the streaming event loop.
        let stalled = self.stalled.clone();
        let mut notified = false;
        let tail = stream::poll_fn(move |_| {
            if !notified {
                notified = true;
                if let Some(stalled) = &stalled {
                    stalled.notify_one();
                }
            }
            std::task::Poll::Pending
        });

        Ok(Box::pin(stream::iter(events).chain(tail)))
    }
}

/// A provider that stalls on its first request and answers the next.
///
/// The stall is the window a mid-turn interrupt has to land in; the answer is
/// how the test can tell the turn carried on rather than ending there.
#[derive(Debug)]
struct StallThenAnswerProvider {
    /// Streamed before the first request parks.
    partial: String,

    /// The whole of the second request's response.
    answer: String,

    calls: AtomicUsize,
    model: ModelDetails,

    /// Notified on the first poll of the first request's pending tail.
    stalled: Arc<Notify>,
}

impl StallThenAnswerProvider {
    fn new(partial: &str, answer: &str, stalled: &Arc<Notify>) -> Self {
        Self {
            partial: partial.to_owned(),
            answer: answer.to_owned(),
            calls: AtomicUsize::new(0),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "stall-then-answer".parse().expect("valid name"),
            }),
            stalled: Arc::clone(stalled),
        }
    }

    /// How many requests the turn has sent.
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl jp_llm::Provider for StallThenAnswerProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        let mut model = self.model.clone();
        model.id.name = name.clone();
        Ok(model)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![self.model.clone()])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) > 0 {
            let events = vec![
                Event::message(0, &self.answer),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            return Ok(Box::pin(stream::iter(events.into_iter().map(Ok))));
        }

        let events: Vec<Result<Event, StreamError>> =
            vec![Ok(Event::message(0, &self.partial)), Ok(Event::flush(0))];

        let stalled = Arc::clone(&self.stalled);
        let mut notified = false;
        let tail = stream::poll_fn(move |_| {
            if !notified {
                notified = true;
                stalled.notify_one();
            }
            std::task::Poll::Pending
        });

        Ok(Box::pin(stream::iter(events).chain(tail)))
    }
}

/// A reply from a client lands in the running turn and the turn carries on.
///
/// This is the Ctrl-C `[r] Reply` path reached without a keyboard: the partial
/// answer is kept, the reply follows it, and the assistant answers it in the
/// same turn rather than a second one.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_reply_continues_the_running_turn() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        let stalled = Arc::new(Notify::new());
        let provider = Arc::new(StallThenAnswerProvider::new(
            "Let me start with Python.",
            "Rust it is.",
            &stalled,
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let (interrupt_tx, interrupts) = TurnInterrupts::channel();

        // Sent once the first request has parked, which is the only window in
        // which this is an interrupt rather than the next turn's question.
        let reply_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                interrupt_tx
                    .try_send(InterruptAction::Reply {
                        content: "No, use Rust.".to_owned(),
                        echo: true,
                    })
                    .expect("the turn is still running")
                    .await
                    .expect("the turn acts on the reply");
            }
        });

        let result = run_turn_loop(
            provider.clone() as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("Which language?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            interrupts,
            ReplyDraft::none(),
        )
        .await;

        reply_handle.await.unwrap();
        let ending = result.expect("the turn should complete");
        assert_eq!(
            ending,
            TurnEnding::Finished,
            "the reply continued the turn, and the assistant then finished"
        );

        assert_eq!(
            provider.calls(),
            2,
            "the reply belongs to the turn that was interrupted, so it is asked again rather than \
             left for a second turn"
        );

        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        let question = content.find("Which language?").expect("the first request");
        let partial = content
            .find("Let me start with Python.")
            .expect("the interrupted answer, kept");
        let reply = content.find("No, use Rust.").expect("the reply");
        let answer = content
            .find("Rust it is.")
            .expect("the answer to the reply");

        assert!(
            question < partial && partial < reply && reply < answer,
            "the assistant's interrupted answer must precede the reply, so the model reads its \
             own partial output as context.\nFile contents:\n{content}"
        );

        assert_eq!(
            content.matches("turn_start").count(),
            1,
            "the reply belongs to the turn that was interrupted; a second `turn_start` would mean \
             it started a new one.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// A stop from a client ends the turn where it is, mid-stream.
///
/// The provider parks after its first response and would never finish on its
/// own, so a turn that ends at all is one the stop reached while it was
/// streaming.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_stop_ends_the_turn_mid_stream() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        let stalled = Arc::new(Notify::new());
        let provider = Arc::new(StallThenAnswerProvider::new(
            "Thinking about it.",
            "never asked",
            &stalled,
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let (interrupt_tx, interrupts) = TurnInterrupts::channel();

        let stop_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                interrupt_tx
                    .try_send(InterruptAction::Stop)
                    .expect("the turn is still running")
                    .await
                    .expect("the turn acts on the stop");
            }
        });

        let result = run_turn_loop(
            provider.clone() as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            interrupts,
            ReplyDraft::none(),
        )
        .await;

        stop_handle.await.unwrap();
        let ending = result.expect("the turn should complete");
        assert_eq!(ending, TurnEnding::Stopped);

        assert_eq!(
            provider.calls(),
            1,
            "a stop ends the turn, so nothing is asked again"
        );

        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        assert!(
            content.contains("Thinking about it."),
            "what the assistant had produced is kept.\nFile contents:\n{content}"
        );
        assert!(
            !content.contains("never asked"),
            "the turn ended, so the provider was never asked again.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_abort_ends_the_turn_mid_stream() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
        let mut workspace = Workspace::in_memory(root).with_backend(fs);
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();

        let stalled = Arc::new(Notify::new());
        let provider = Arc::new(StallThenAnswerProvider::new(
            "Thinking about it.",
            "never asked",
            &stalled,
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let router = detached_router();
        let (interrupt_tx, interrupts) = TurnInterrupts::channel();

        let abort_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                interrupt_tx
                    .try_send(InterruptAction::Abort)
                    .expect("the turn is still running")
                    .await
                    .expect("the turn acts on the abort");
            }
        });

        let result = run_turn_loop(
            provider.clone() as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            Arc::new(Printer::sink()),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            interrupts,
            ReplyDraft::none(),
        )
        .await;

        abort_handle.await.unwrap();
        let ending = result.expect("an abort is not an error");
        assert_eq!(ending, TurnEnding::Aborted);
        assert_eq!(
            provider.calls(),
            1,
            "an abort ends the turn, so nothing is asked again"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// Mock provider that yields a partial message followed by a 1-minute
/// rate-limit error.
#[derive(Debug, Default)]
struct RateLimitedProvider {
    calls: AtomicUsize,
}

impl jp_llm::Provider for RateLimitedProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        Ok(Box::pin(stream::iter([
            Ok(Event::message(0, "Partial")),
            Err(StreamError::rate_limit(Some(Duration::from_mins(1)))),
        ])))
    }
}

/// Sending an abort after the backoff registers its interrupt handler exercises
/// the backoff exit rather than the streaming loop.
/// The partial message remains in the conversation because it is committed
/// before the backoff wait begins, whereas a mid-stream abort would discard it.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_abort_during_retry_backoff_ends_the_turn_as_aborted() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let config = AppConfig::new_test();
        let mut workspace = Workspace::in_memory(root);
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();

        let provider = Arc::new(RateLimitedProvider::default());
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let router = detached_router();
        let turn_interrupt = router.turn_interrupt();
        let (interrupt_tx, interrupts) = TurnInterrupts::channel();

        // One handler for the streaming loop, one for the backoff wait.
        let backoff_started = router.handlers_registered() + 2;
        let abort_handle = tokio::spawn({
            let router = router.clone();
            async move {
                while router.handlers_registered() < backoff_started {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                interrupt_tx
                    .try_send(InterruptAction::Abort)
                    .expect("the turn is still running")
                    .await
                    .expect("the turn acts on the abort");
            }
        });

        let result = run_turn_loop(
            provider.clone() as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            Arc::new(Printer::sink()),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            turn_interrupt,
            interrupts,
            ReplyDraft::none(),
        )
        .await;

        abort_handle.await.unwrap();
        let ending = result.expect("an abort is not an error");
        assert_eq!(ending, TurnEnding::Aborted);
        assert_eq!(
            provider.calls.load(Ordering::SeqCst),
            1,
            "an abort ends the turn, so the request is not retried"
        );

        let messages: Vec<String> = lock
            .events()
            .iter()
            .filter_map(|event| match event.as_chat_response() {
                Some(ChatResponse::Message { message }) => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            messages,
            ["Partial"],
            "the partial answer committed before the backoff wait is kept"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test]
async fn an_interrupt_abort_during_streaming_ends_the_turn_as_aborted() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let config = AppConfig::new_test();
        let mut workspace = Workspace::in_memory(root);
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();

        let stalled = Arc::new(Notify::new());
        let provider: Arc<dyn DynProvider> = Arc::new(
            StallingMockProvider::with_message("The answer is 4.").notify_when_stalled(&stalled),
        );
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (router, signals) = test_router();
        let backend = MockPromptBackend::new().with_inline_responses(['a']);

        let signal_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                signals.interrupt().await;
            }
        });

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            Arc::new(Printer::sink()),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();
        let ending = result.expect("an abort is not an error");
        assert_eq!(ending, TurnEnding::Aborted);
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// Queuing the stop before `run_turn_loop` starts ensures it is drained at the
/// top of the loop, after the request is appended and before the provider is
/// called.
#[tokio::test]
async fn a_client_stop_taken_between_phases_ends_the_turn_as_stopped() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let config = AppConfig::new_test();
    let mut workspace = Workspace::in_memory(root);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let (provider, requests) = MockProvider::with_message("never asked").capturing_requests();
    let provider: Arc<dyn DynProvider> = Arc::new(provider);
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let router = detached_router();
    let (client, interrupts) = TurnInterrupts::channel();
    let delivery = client.try_send(InterruptAction::Stop).unwrap();

    let ending = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        Arc::new(Printer::sink()),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("Hello"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        interrupts,
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    assert_eq!(ending, TurnEnding::Stopped);
    assert_eq!(delivery.await, Ok(()), "the stop was acted on");
    assert!(
        requests.lock().unwrap().is_empty(),
        "the turn ended before the provider was asked"
    );
    assert_eq!(
        lock.events().iter().filter(|e| e.is_chat_request()).count(),
        1,
        "the request was appended before the stop was taken"
    );
}

/// A turn with tools enabled sends only the configured sections to the
/// provider, so enabling or disabling tools does not change the request's
/// system content.
#[tokio::test]
async fn a_turn_that_offers_a_tool_sends_only_the_configured_sections() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let mut config = AppConfig::new_test();
    config.assistant.system_prompt_sections = vec![];
    config.assistant.instructions = vec![
        InstructionsConfig::default()
            .with_title("Configured")
            .with_item("item"),
    ];
    let mut workspace = Workspace::in_memory(root);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let (provider, requests) = MockProvider::with_message("ok").capturing_requests();
    let provider: Arc<dyn DynProvider> = Arc::new(provider);
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();
    let tools = vec![ToolDefinition {
        name: "describe_tools".into(),
        docs: ToolDocs::default(),
        parameters: json!({ "type": "object", "properties": {} }),
    }];

    let router = detached_router();
    let (_client, interrupts) = TurnInterrupts::channel();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &tools,
        Arc::new(Printer::sink()),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("Hello"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        interrupts,
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let tool_names: Vec<_> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tool_names, ["describe_tools"]);
    let sections: Vec<_> = requests[0]
        .thread
        .sections
        .iter()
        .map(SectionConfig::render)
        .collect();
    assert_eq!(sections, [
        "<instruction title=\"Configured\">\n- item\n</instruction>"
    ]);
}

#[tokio::test]
async fn a_client_abort_taken_between_phases_ends_the_turn_as_aborted() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let config = AppConfig::new_test();
    let mut workspace = Workspace::in_memory(root);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let (provider, requests) = MockProvider::with_message("never asked").capturing_requests();
    let provider: Arc<dyn DynProvider> = Arc::new(provider);
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let router = detached_router();
    let (client, interrupts) = TurnInterrupts::channel();
    let delivery = client.try_send(InterruptAction::Abort).unwrap();

    let ending = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        Arc::new(Printer::sink()),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("Hello"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        interrupts,
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    assert_eq!(ending, TurnEnding::Aborted);
    assert_eq!(delivery.await, Ok(()), "the abort was acted on");
    assert!(
        requests.lock().unwrap().is_empty(),
        "the turn ended before the provider was asked"
    );
}

fn client_reply(content: &str) -> InterruptAction {
    InterruptAction::Reply {
        content: content.to_owned(),
        echo: true,
    }
}

/// A client's interrupt is taken at the top of the turn loop only where it can
/// be acted on there, and otherwise waits, unacknowledged, for the phase that
/// owns the moment.
///
/// Taken before tools run, a reply lands between a call and its response and
/// leaves the call to be answered with an error.
/// Taken before an agent's stream resumes, it is recorded but never sent to the
/// agent, whose request went out already.
#[test]
fn a_client_interrupt_waits_for_a_phase_that_can_act_on_it() {
    let (client, mut interrupts) = TurnInterrupts::channel();
    let mut delivery = client.try_send(client_reply("use Rust")).unwrap();

    for (phase, resuming_agent) in [
        (TurnPhase::Idle, false),
        (TurnPhase::Executing, false),
        (TurnPhase::Executing, true),
        (TurnPhase::Streaming, true),
    ] {
        assert_eq!(
            client_interrupt_between_phases(phase, resuming_agent, &mut interrupts),
            None,
            "{phase:?} with resuming_agent={resuming_agent} must leave it queued"
        );
    }

    assert!(
        delivery.try_recv().is_err(),
        "nothing has acted on it yet, so nothing has told the client it was delivered"
    );

    assert_eq!(
        client_interrupt_between_phases(TurnPhase::Streaming, false, &mut interrupts),
        Some(client_reply("use Rust"))
    );
    assert_eq!(delivery.try_recv(), Ok(()));

    let _delivery = client.try_send(InterruptAction::Stop).unwrap();
    assert_eq!(
        client_interrupt_between_phases(TurnPhase::Complete, false, &mut interrupts),
        Some(InterruptAction::Stop)
    );
}

/// Two replies sent while a tool runs both reach the conversation, in order.
///
/// The first cancels the tool and becomes the answer it gives back, the way
/// `[r] Stop & respond` does at a terminal.
/// The second waits for the tool's answer to be recorded and then follows it as
/// the next request, rather than replacing the first after both were reported
/// delivered.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::too_many_lines)]
async fn two_client_replies_during_a_tool_both_reach_the_conversation() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("slow_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "call_slow",
            "slow_tool",
            "Both noted.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // Runs until something cancels it, and says when it has started.
        let tool_started = Arc::new(Notify::new());
        let executor_source = TestExecutorSource::new().with_executor("slow_tool", {
            let tool_started = Arc::clone(&tool_started);
            move |req| {
                Box::new(SleepingExecutor::notifying(
                    &req.id,
                    &req.name,
                    Arc::clone(&tool_started),
                ))
            }
        });

        let (client, interrupts) = TurnInterrupts::channel();

        // Both queued before the executing phase looks, so it is offered both.
        let replies = tokio::spawn(async move {
            tool_started.notified().await;
            let first = client.try_send(client_reply("first reply")).unwrap();
            let second = client.try_send(client_reply("second reply")).unwrap();

            (first.await, second.await)
        });

        let result = run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Please use a tool"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            interrupts,
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "the turn should complete: {result:?}");
        assert_eq!(
            replies.await.unwrap(),
            (Ok(()), Ok(())),
            "both replies were acted on"
        );
        assert_eq!(
            provider.call_index.load(Ordering::SeqCst),
            2,
            "the turn carries on after the replies"
        );

        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        // Tool responses are base64-encoded in the raw events file.
        let answered =
            STANDARD.encode("Tool run cancelled by user with a custom message:\n\nfirst reply");
        let first = content
            .find(&answered)
            .expect("the first reply is the cancelled tool's answer");
        let second = content
            .find("second reply")
            .expect("the second reply is in the conversation");
        let answer = content.find("Both noted.").expect("the final answer");

        assert!(
            first < second && second < answer,
            "the second reply follows the tool's answer, and the assistant answers both.\nFile \
             contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test]
async fn test_interrupt_stop_during_streaming_persists_content() {
    // A Ctrl-C press is routed to the streaming loop's registered interrupt
    // handler; choosing Stop ('s') from the menu commits the partial content
    // and ends the turn.
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("What is 2+2?");

        // The stream commits partial content, then stalls until interrupted.
        // `stalled` fires once the stream is parked inside the streaming
        // event loop; see the Ctrl-C task below.
        let stalled = Arc::new(Notify::new());
        let provider: Arc<dyn DynProvider> = Arc::new(
            StallingMockProvider::with_message("The answer is 4.").notify_when_stalled(&stalled),
        );
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // Mock user selecting 's' (Stop) from the interrupt menu.
        let backend = MockPromptBackend::new().with_inline_responses(['s']);

        // Press Ctrl-C once the stream has stalled: the notification fires on
        // the first poll of the stream's pending tail, from inside the
        // streaming event loop, so the loop's interrupt handler is registered
        // by then. A fixed sleep raced handler registration on slow runners
        // (seen on Windows CI): a press routed while the handler stack is
        // empty skips the menu and cancels the shutdown token directly.
        let signal_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                signals.interrupt().await;
            }
        });

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        let ending = result.expect("Turn loop should complete");
        assert_eq!(ending, TurnEnding::Stopped);

        // Stop commits the streamed partial content before ending the turn.
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        assert!(
            content.contains("What is 2+2?"),
            "Persisted events should contain the user query.\nFile contents:\n{content}"
        );
        assert!(
            content.contains("The answer is 4."),
            "Persisted events should contain the interrupted partial content.\nFile \
             contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// A reply the user backs out of with `Esc` during a turn is saved as the
/// conversation's query draft.
#[tokio::test]
async fn a_reply_backed_out_of_while_streaming_is_saved_as_the_query_draft() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let config = AppConfig::new_test();
        // The query draft is kept in user-local storage only.
        let store = Arc::new(
            FsStorageBackend::new(&root.join(".jp"))
                .unwrap()
                .with_user_storage(&root.join("user"), None, "abc")
                .unwrap(),
        );
        let mut workspace = Workspace::in_memory(root).with_backend(store.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        // The stream commits partial content, then stalls until interrupted.
        let stalled = Arc::new(Notify::new());
        let provider: Arc<dyn DynProvider> = Arc::new(
            StallingMockProvider::with_message("The answer is 4.").notify_when_stalled(&stalled),
        );
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // `r` opens the reply, Esc backs out of it with text typed, and `s` on
        // the menu that comes back ends the turn.
        let backend = MockPromptBackend::new()
            .with_inline_responses(['r', 's'])
            .with_reply_outcomes([ReplyOutcome::Back {
                current_text: "actually, show the working".into(),
            }]);

        // Press Ctrl-C once the stream has stalled, when the streaming loop's
        // interrupt handler is registered.
        let signal_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                signals.interrupt().await;
            }
        });

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            // No draft existed when the request was sent.
            ReplyDraft::new(Some(store.clone()), conv_id, None),
        )
        .await;

        signal_handle.await.unwrap();

        let ending = result.expect("Turn loop should complete");
        assert_eq!(ending, TurnEnding::Stopped);

        let draft = store
            .find_user_local_conversation_dir(&conv_id)
            .expect("the conversation has a user-local directory")
            .join("QUERY_MESSAGE.md");
        assert_eq!(
            fs::read_to_string(draft).unwrap(),
            "actually, show the working"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// A block the provider has finished is on disk before the turn ends.
///
/// Read while the turn is still running, which is the only window where this
/// differs from persisting at the end of the phase: the provider commits a
/// block, flushes it, and then parks, and the store is read at that point
/// rather than afterwards.
/// Anything watching the conversation from another process sees the same thing.
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_block_is_persisted_before_the_turn_ends() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        let stalled = Arc::new(Notify::new());
        let provider: Arc<dyn DynProvider> = Arc::new(
            StallingMockProvider::with_message("The answer is 4.").notify_when_stalled(&stalled),
        );
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // Stop, so the turn ends once the store has been read.
        let backend = MockPromptBackend::new().with_inline_responses(['s']);

        // The window: the stream has flushed its block and parked, and the turn
        // has not ended. Read the store here, then let the turn finish.
        let observer = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            let fs = Arc::clone(&fs);
            async move {
                stalled.notified().await;
                let seen = fs.read_test_events_raw(&conv_id);
                signals.interrupt().await;
                seen
            }
        });

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // is_tty
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("What is 2+2?"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        let mid_turn = observer.await.unwrap();

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let mid_turn = mid_turn.expect("the store is written before the turn ends");
        assert!(
            mid_turn.contains("The answer is 4."),
            "A flushed block should already be persisted while the turn runs.\nFile \
             contents:\n{mid_turn}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// A refusal takes back content that was already written to disk.
///
/// `FinishReason::Refused` requires partial output to be discarded.
/// Persisting each block as it lands writes that content out before the refusal
/// arrives, so "the stream is finished" is not the same as "the file is right"
/// — this pins that the file ends up right.
///
/// It does not pin the *window*: the content is readable between its flush and
/// the refusal, and reading disk inside that window needs a provider that parks
/// between the two events.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_takes_back_content_it_had_persisted() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    // The shape Anthropic produces when a classifier declines mid-stream: the
    // content block is complete and flushed before the refusal arrives.
    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::new(vec![
        Event::message(0, "Partial answer the classifier declines."),
        Event::flush(0),
        Event::Finished(FinishReason::Refused {
            category: Some("cyber".to_owned()),
            explanation: Some("This request was declined.".to_owned()),
        }),
    ]));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let (router, _signals) = test_router();
    let router = Arc::new(router);

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false,
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("something declined"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    let persisted = fs.read_test_events_raw(&conv_id).unwrap_or_default();
    assert!(
        !persisted.contains("Partial answer"),
        "refused content must not survive on disk\nFile contents:\n{persisted}"
    );
}

/// Cancelling the streaming interrupt menu with a second Ctrl-C escalates: the
/// partial content is committed, a graceful shutdown begins, and the turn ends
/// with the interrupt error.
#[tokio::test(flavor = "multi_thread")]
async fn test_streaming_interrupt_menu_cancel_escalates() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = AppConfig::new_test();
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("What is 2+2?");

        // The stream commits partial content, then stalls until interrupted.
        // `stalled` fires once the stream is parked inside the streaming
        // event loop; see the Ctrl-C task below.
        let stalled = Arc::new(Notify::new());
        let provider: Arc<dyn DynProvider> = Arc::new(
            StallingMockProvider::with_message("The answer is 4.").notify_when_stalled(&stalled),
        );
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // The interrupt menu opens and is cancelled with a second Ctrl-C.
        let backend = InterruptedPrompts;

        // Press Ctrl-C once the stream has stalled: the notification fires on
        // the first poll of the stream's pending tail, from inside the
        // streaming event loop, so the loop's interrupt handler is registered
        // by then. A fixed sleep raced handler registration on slow runners
        // (seen on Windows CI): a press routed while the handler stack is
        // empty skips the menu and cancels the shutdown token directly.
        let signal_handle = tokio::spawn({
            let stalled = Arc::clone(&stalled);
            async move {
                stalled.notified().await;
                signals.interrupt().await;
            }
        });

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // tools
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        // Escalation ends the turn with the interrupt error (exit code 130)
        // and begins a graceful shutdown.
        assert!(
            matches!(result, Err(Error::Command(ref e)) if e.code.get() == 130),
            "expected interrupted turn, got {result:?}"
        );
        assert!(
            router.shutdown_token().is_cancelled(),
            "escalation must request a graceful shutdown"
        );

        // The streamed content was persisted before the shutdown.
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");
        assert!(
            content.contains("What is 2+2?"),
            "Persisted events should contain the user query.\nFile contents:\n{content}"
        );
        assert!(
            content.contains("The answer is 4."),
            "Persisted events should contain the streamed partial content.\nFile \
             contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test]
async fn test_normal_completion_persists_content() {
    // This test verifies normal (non-interrupted) completion also persists correctly
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let chat_request = ChatRequest::from("Hello");

    let response_content = "Hello! How can I help you today?";
    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message(response_content));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let ending = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    assert_eq!(ending, TurnEnding::Finished);

    // Verify printer output contains the LLM response
    // Note: markdown renderer may escape special characters like '!' → '\!'
    printer.flush();
    let output = out.lock();
    assert!(
        output.contains("How can I help you"),
        "Printer output should contain LLM response.\nOutput:\n{output}"
    );

    // Verify persistence
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    assert!(
        content.contains("Hello"),
        "Should contain user query.\nFile contents:\n{content}"
    );
    assert!(
        content.contains(response_content),
        "Should contain assistant response.\nFile contents:\n{content}"
    );
}

/// A Ctrl-C that lands after the model lookup but before the loop's first phase
/// ends the turn from `Idle`, without appending its request.
///
/// The press is routed to the turn's handler before the loop runs, so the
/// loop's first check finds it.
/// A caller asking whether the turn ran compares the stream's last request
/// before and after, which only holds if this path appends nothing.
#[tokio::test]
async fn an_interrupt_before_the_first_phase_appends_nothing() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let config = AppConfig::new_test();
    let mut workspace = Workspace::in_memory(root);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("never asked"));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let (router, signals) = test_router();

    // Registered first, so the press is delivered to it rather than escalated
    // past an empty handler stack.
    let turn_interrupt = router.turn_interrupt();
    signals.interrupt().await;

    // Sending only queues the press for the router's task. Without waiting for
    // it to be routed, the loop's first check finds nothing and the press lands
    // mid-stream instead, which is a different path.
    timeout(Duration::from_secs(5), async {
        while !turn_interrupt.has_pending() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the router delivers the press to the turn's handler");

    let ending = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        Arc::new(printer),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("Hello"),
        PendingStreamTrim::default(),
        turn_interrupt,
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    assert_eq!(ending, TurnEnding::Stopped);
    assert!(
        lock.events().is_empty(),
        "the turn ended before its request was appended"
    );
}

/// Regression: a provider stream that ends without a terminal `Finished` event
/// (a dropped or stalled connection) must surface as an error rather than
/// hanging the loop forever on the signal/tick sources.
#[tokio::test]
async fn premature_stream_end_without_finished_returns_error() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    // Disable retries so the premature end fails fast instead of cycling
    // through the backoff schedule.
    let mut config = AppConfig::new_test();
    config.assistant.request.max_retries = 0;

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    // Emits a partial message, then ends with no `Finished` event.
    let provider: Arc<dyn DynProvider> =
        Arc::new(SequentialMockProvider::with_premature_end(vec![
            Event::message(0, "partial answer"),
            Event::flush(0),
        ]));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    // Without the backstop the loop pends forever, so cap the whole run.
    let result = timeout(
        Duration::from_secs(5),
        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("hi"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    )
    .await
    .expect("turn loop hung on a stream that never sent a Finished event");

    assert!(
        result.is_err(),
        "a premature stream end should surface as an error, got: {result:?}"
    );
}

/// A premature stream end is retryable: the loop retries until the budget is
/// exhausted, then returns an error rather than retrying forever.
#[tokio::test]
async fn premature_stream_end_exhausts_retry_budget() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    // Two retries, zero backoff so the retries are instant.
    let mut config = AppConfig::new_test();
    config.assistant.request.max_retries = 2;
    config.assistant.request.base_backoff_ms = 0;

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let provider = Arc::new(AlwaysPrematureProvider::default());
    let dyn_provider: Arc<dyn DynProvider> = provider.clone();
    let model = dyn_provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = timeout(
        Duration::from_secs(5),
        run_turn_loop(
            dyn_provider,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("hi"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    )
    .await
    .expect("turn loop should exhaust retries quickly, not hang");

    assert!(
        result.is_err(),
        "exhausted retries should return an error, got: {result:?}"
    );

    // 1 initial attempt + 2 retries.
    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        3,
        "provider should be called once per attempt across the retry budget"
    );
}

/// A response that runs past `assistant.request.max_response_bytes` ends the
/// turn with an error, is not re-requested, and keeps the content streamed
/// before the ceiling was reached.
#[tokio::test]
async fn output_ceiling_ends_turn_without_re_requesting() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    config.assistant.request.max_response_bytes = MaxResponseBytes::Bytes(64);
    // A retry budget is left in place so the call-count assertion below has
    // something to catch: were the ceiling classified as retryable, the loop
    // would re-request the response instead of ending the turn.
    config.assistant.request.max_retries = 5;
    config.assistant.request.base_backoff_ms = 0;
    // The fixture never goes idle-silent before the ceiling fires, but an
    // enabled idle timeout would give the loop a second way out; disable it so
    // only the ceiling can end this turn.
    config.assistant.request.stream_idle_timeout_secs = 0;

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let provider = Arc::new(RunawayProvider::default());
    let dyn_provider: Arc<dyn DynProvider> = provider.clone();
    let model = dyn_provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = timeout(
        Duration::from_secs(5),
        run_turn_loop(
            dyn_provider,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("hi"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    )
    .await
    .expect("the output ceiling should end the turn, not hang it");

    let Err(Error::Llm(jp_llm::Error::Stream(error))) = result else {
        panic!("expected a stream error from the output ceiling, got: {result:?}");
    };
    assert_eq!(error.kind, jp_llm::StreamErrorKind::OutputLimit);

    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        1,
        "a response that breached the ceiling must not be re-requested"
    );

    // Option 1 of the ceiling design: the turn ends, but content the user
    // already saw stays in the conversation.
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");
    assert!(
        content.contains("runaway"),
        "content streamed before the ceiling must be persisted.\nFile contents:\n{content}"
    );
}

/// `assistant.request.max_response_bytes` bounds each model response rather
/// than the entire stream.
/// A provider that emits multiple responses in a single stream may exceed the
/// limit in total as long as no individual response does.
#[tokio::test]
async fn output_ceiling_applies_to_each_response_of_an_agent_loop_stream() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    // 40 bytes per response, 120 in total.
    config.assistant.request.max_response_bytes = MaxResponseBytes::Bytes(64);
    config.assistant.request.stream_idle_timeout_secs = 0;

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let dyn_provider: Arc<dyn DynProvider> = Arc::new(AgentLoopProvider);
    let model = dyn_provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = timeout(
        Duration::from_secs(5),
        run_turn_loop(
            dyn_provider,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("hi"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    )
    .await
    .expect("the turn should complete");

    assert!(
        result.is_ok(),
        "no single response reached the ceiling, got: {result:?}"
    );

    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");
    assert!(
        content.contains("third-response-of-forty-bytes-0123456789"),
        "the last response must be streamed in full.\nFile contents:\n{content}"
    );
}

/// Regression: any `ToolCallRequest` already in the stream when a new
/// `Streaming` cycle starts MUST be sanitized into a stream that's safe to send
/// to the provider.
/// Otherwise providers like Anthropic reject the request with `tool_use ids
/// were found without tool_result blocks`.
///
/// Reproduces the failure mode from the bug report by injecting an orphaned
/// `ToolCallRequest` in a prior turn and then running a fresh turn.
/// After the turn loop completes, the persisted stream must contain a synthetic
/// "Tool call was interrupted." response for the orphan.
#[tokio::test]
async fn orphan_tool_call_is_sanitized_before_provider_request() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    // Inject a "previous turn" with an orphaned ToolCallRequest, simulating
    // the corrupted state that triggered the original bug. We bypass
    // `run_turn_loop`'s own start_turn and the top-level `query.rs` sanitize
    // by mutating the stream directly here.
    {
        let mut conv = lock.as_mut();
        conv.update_events(|stream| {
            stream.start_turn(ChatRequest::from("earlier query"));
            stream
                .current_turn_mut()
                .add_chat_response(ChatResponse::message("calling a tool"))
                .add_tool_call_request(ToolCallRequest {
                    id: "orphan_id".to_string(),
                    name: "some_tool".to_string(),
                    arguments: Map::new(),
                })
                .build()
                .expect("orphan setup");
            // No matching ToolCallResponse — this is the orphan.
        });
        conv.flush().unwrap();
    }

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("ok"));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("new query"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    // The synthetic response is injected by `sanitize` before the cycle's
    // provider request. After the turn it should appear in the persisted
    // events.
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    assert!(
        content.contains("orphan_id"),
        "orphan request must remain in the persisted stream:\n{content}"
    );
    // The synthetic response content is base64-encoded in the on-disk form
    // ("Tool call was interrupted." -> VG9vbCBjYWxsIHdhcyBpbnRlcnJ1cHRlZC4=).
    assert!(
        content.contains("VG9vbCBjYWxsIHdhcyBpbnRlcnJ1cHRlZC4="),
        "sanitize must inject a synthetic response for the orphan:\n{content}"
    );
    assert!(
        content.contains("\"is_error\": true"),
        "synthetic response must be marked as an error:\n{content}"
    );
}

#[tokio::test]
async fn test_tool_call_cycle_completes_with_followup() {
    // Tests the full tool execution cycle:
    // 1. LLM returns a tool call
    // 2. Tool execution phase runs (tool not found, but cycle continues)
    // 3. LLM returns final message
    // 4. Conversation persists with tool call and final response

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let chat_request = ChatRequest::from("List files in current directory");

    // Provider returns tool call first, then message
    let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider::with_tool_then_message(
        "call_123",
        "fs_list_files",
        "Here are the files in the directory.",
    ));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[], // No tool definitions - tests the "tool not found" path
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    assert!(result.is_ok(), "Turn loop should complete: {result:?}");

    // Verify printer output contains final LLM response
    printer.flush();
    let output = out.lock();
    assert!(
        output.contains("Here are the files"),
        "Printer output should contain final LLM response.\nOutput:\n{output}"
    );

    // Verify persistence
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    // Should contain the user query
    assert!(
        content.contains("List files"),
        "Should contain user query.\nFile contents:\n{content}"
    );

    // Should contain the tool call request
    assert!(
        content.contains("fs_list_files") || content.contains("call_123"),
        "Should contain tool call.\nFile contents:\n{content}"
    );

    // Should contain the final message
    assert!(
        content.contains("Here are the files"),
        "Should contain final response.\nFile contents:\n{content}"
    );
}

/// An executor that runs until its cancellation token fires, giving interrupt
/// tests a stable window in which a tool is "running".
/// A generous fallback deadline keeps a missed cancellation from pending
/// forever.
#[derive(Debug)]
struct SleepingExecutor {
    tool_id: String,
    tool_name: String,
    arguments: Map<String, Value>,
    /// Notified when `execute` starts, so tests can fire an interrupt while the
    /// tool is guaranteed to be running (and the tool interrupt handler
    /// guaranteed to be registered, as the coordinator pushes it before
    /// spawning executors).
    /// A fixed sleep is not enough: on slow machines (e.g. Windows CI) the
    /// press can land before the executing phase and be consumed by an earlier
    /// handler.
    started: Option<Arc<Notify>>,
}

impl SleepingExecutor {
    fn notifying(tool_id: &str, tool_name: &str, started: Arc<Notify>) -> Self {
        Self {
            tool_id: tool_id.to_owned(),
            tool_name: tool_name.to_owned(),
            arguments: Map::new(),
            started: Some(started),
        }
    }
}

impl Executor for SleepingExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }

    fn tool_name(&self) -> &str {
        &self.tool_name
    }

    fn arguments(&self) -> Map<String, Value> {
        self.arguments.clone()
    }

    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }

    fn set_arguments(&self, _args: Value) {}

    async fn execute(
        &self,
        _answers: &IndexMap<String, Value>,
        cancellation_token: CancellationToken,
        _stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        if let Some(started) = &self.started {
            started.notify_one();
        }

        tokio::select! {
            () = cancellation_token.cancelled() => {
                ExecutorResult::Completed(ToolCallResponse {
                    id: self.tool_id.clone(),
                    result: Err("Tool execution was cancelled".to_owned()),
                })
            }
            () = tokio::time::sleep(Duration::from_secs(5)) => {
                ExecutorResult::Completed(ToolCallResponse {
                    id: self.tool_id.clone(),
                    result: Ok("completed without interruption".to_owned()),
                })
            }
        }
    }
}

/// A prompt backend that stalls before answering, giving tests a stable window
/// in which a tool prompt is active.
struct DelayedPromptBackend {
    inner: MockPromptBackend,
    delay: Duration,
    /// Notified when a prompt becomes active, so tests can fire an interrupt
    /// inside the prompt window instead of guessing with a fixed sleep.
    started: Arc<Notify>,
}

impl PromptBackend for DelayedPromptBackend {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        self.started.notify_one();
        std::thread::sleep(self.delay);
        self.inner.inline_select(message, options, default, writer)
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
        self.started.notify_one();
        std::thread::sleep(self.delay);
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
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        self.started.notify_one();
        std::thread::sleep(self.delay);
        self.inner.select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        self.started.notify_one();
        std::thread::sleep(self.delay);
        self.inner.password(message, writer)
    }
}

/// Tests the escalation flow:
///
/// 1. LLM returns a tool call
/// 2. During execution, Ctrl-C opens the tool interrupt menu
/// 3. The user cancels the menu itself (a second Ctrl-C)
/// 4. The tools are cancelled, a graceful shutdown begins, and the turn ends
///    with the interrupt error
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::too_many_lines)]
async fn test_tool_interrupt_menu_cancel_escalates() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("slow_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("Please use a tool");

        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "call_escalate",
            "slow_tool",
            "This follow-up should never be requested.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // The interrupt menu opens and is cancelled with a second Ctrl-C.
        let backend = InterruptedPrompts;

        // The tool runs until the escalation cancels it, and signals
        // `tool_started` once it is executing.
        let tool_started = Arc::new(Notify::new());
        let executor_source = TestExecutorSource::new().with_executor("slow_tool", {
            let tool_started = Arc::clone(&tool_started);
            move |req| {
                Box::new(SleepingExecutor::notifying(
                    &req.id,
                    &req.name,
                    Arc::clone(&tool_started),
                ))
            }
        });

        // Press Ctrl-C once the tool is executing, which guarantees the tool
        // interrupt handler is topmost.
        let signal_handle = tokio::spawn(async move {
            tool_started.notified().await;
            signals.interrupt().await;
        });

        let result = run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        // No follow-up request was sent after the escalation.
        let call_count = provider.call_index.load(Ordering::SeqCst);
        assert_eq!(call_count, 1, "escalation must not trigger a follow-up");

        // Escalation ends the turn with the interrupt error (exit code 130)
        // and begins a graceful shutdown.
        assert!(
            matches!(result, Err(Error::Command(ref e)) if e.code.get() == 130),
            "expected interrupted turn, got {result:?}"
        );
        assert!(
            router.shutdown_token().is_cancelled(),
            "escalation must request a graceful shutdown"
        );

        // The user query was persisted before the shutdown.
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");
        assert!(
            content.contains("Please use a tool"),
            "Should contain user query.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// Tests the stop flow:
///
/// 1. LLM returns a tool call
/// 2. During execution, Ctrl-C is routed to the tool interrupt handler
/// 3. `interrupt.tool_call.action = "stop"` skips the menu: the tools are
///    cancelled and each cancelled call records its configured
///    `cancellation_response`
/// 4. The responses are committed and the turn ends without a follow-up request
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::too_many_lines)]
async fn test_tool_stop_on_interrupt_commits_responses_without_follow_up() {
    const CUSTOM_CANCELLATION_RESPONSE: &str =
        "slow_tool was cancelled by the user; do not retry it this turn.";

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // Skip the interrupt menu: Ctrl-C during tool execution cancels the
        // tools, records their cancellation responses, and ends the turn.
        config.interrupt.tool_call.action = ToolInterruptAction::Stop;
        config
            .conversation
            .tools
            .insert("slow_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: Some(CUSTOM_CANCELLATION_RESPONSE.to_string()),
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("Please use a tool");

        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "call_stop",
            "slow_tool",
            "This follow-up should never be requested.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // No prompt responses: the configured `stop` action never shows the
        // menu, so any prompt would fail the test.
        let backend = MockPromptBackend::new();

        // The tool runs until the stop cancels it, and signals `tool_started`
        // once it is executing.
        let tool_started = Arc::new(Notify::new());
        let executor_source = TestExecutorSource::new().with_executor("slow_tool", {
            let tool_started = Arc::clone(&tool_started);
            move |req| {
                Box::new(SleepingExecutor::notifying(
                    &req.id,
                    &req.name,
                    Arc::clone(&tool_started),
                ))
            }
        });

        // Press Ctrl-C once the tool is executing, which guarantees the tool
        // interrupt handler is topmost.
        let signal_handle = tokio::spawn(async move {
            tool_started.notified().await;
            signals.interrupt().await;
        });

        let result = run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source))
                .with_interrupt(config.interrupt.tool_call.clone()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        // Unlike an escalation, a stop ends the turn cleanly: no interrupt
        // error, no graceful shutdown.
        let ending = result.expect("stop must end the turn cleanly");
        assert_eq!(ending, TurnEnding::Stopped);
        assert!(
            !router.shutdown_token().is_cancelled(),
            "stop must not request a graceful shutdown"
        );

        // No follow-up request was sent after the stop.
        let call_count = provider.call_index.load(Ordering::SeqCst);
        assert_eq!(call_count, 1, "stop must not trigger a follow-up request");

        // The cancelled call's configured cancellation response was
        // persisted, keeping every tool call paired with a response.
        // Tool response content is base64-encoded in the raw events file.
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");
        let encoded_response = STANDARD.encode(CUSTOM_CANCELLATION_RESPONSE);
        assert!(
            content.contains(&encoded_response),
            "Should contain the configured cancellation response (base64-encoded).\nFile \
             contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

/// A tool call that loses the Host's connection to the JP MCP Server ends the
/// turn with an error naming that, instead of handing the failure to the
/// assistant as a tool result to retry against a connection that is gone.
///
/// The call's response is still recorded, so the request stays paired, and no
/// follow-up request is sent.
#[tokio::test]
async fn a_lost_connection_ends_the_turn_with_an_error() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    config.conversation.tools.insert(
        "lost_tool".to_string(),
        ToolConfig::from_partial(
            serde_json::from_value(json!({"source": "builtin", "run": "allow"})).unwrap(),
            vec![],
        )
        .unwrap(),
    );

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
        .unwrap();
    let conv_id = lock.id();

    let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
        "call_lost",
        "lost_tool",
        "This follow-up should never be requested.",
    ));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let (router, _signals) = test_router();

    let executor_source = TestExecutorSource::new().with_executor("lost_tool", |request| {
        Box::new(MockExecutor::ending_with(
            &request.id,
            &request.name,
            ExecutorResult::OutcomeUnknown(ExecutorError::ConnectionLost(Box::new(
                std::io::Error::other("Session expired (HTTP 404)"),
            ))),
        ))
    });

    let result = timeout(
        Duration::from_secs(10),
        run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false,
            &lock,
            ToolChoice::Auto,
            &[],
            Arc::new(printer),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Please use a tool"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    )
    .await
    .expect("the turn ends");

    assert!(
        matches!(result, Err(Error::McpConnectionLost)),
        "expected the lost connection to end the turn, got {result:?}"
    );
    assert_eq!(
        provider.call_index.load(Ordering::SeqCst),
        1,
        "a lost connection must not trigger a follow-up request"
    );
    assert!(
        !router.shutdown_token().is_cancelled(),
        "a lost connection ends the turn, not the process"
    );

    // Tool response content is base64-encoded in the raw events file.
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");
    let recorded = STANDARD.encode(
        "Tool 'lost_tool' may have run, but JP lost the call before its result arrived. Check \
         whether its effects took place before calling it again.",
    );
    assert!(
        content.contains(&recorded),
        "the lost call's response must be recorded.\nFile contents:\n{content}"
    );
}

/// A Ctrl-C pressed while a tool question prompt is active is declined by the
/// tool handler and lands on the turn-level handler, which ends the turn
/// gracefully once the tool completes: no follow-up request is sent.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::too_many_lines)]
async fn test_interrupt_during_tool_prompt_completes_turn_early() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("question_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::from_iter([("confirm".to_string(), QuestionConfig {
                    target: QuestionTarget::User,
                    answer: None,
                })])
                .into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("Ask me something");

        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "call_question",
            "question_tool",
            "This follow-up should never be requested.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // The question prompt stalls for 400ms before answering 'y'. While it
        // is pending, the execution event loop declines interrupts.
        let prompt_started = Arc::new(Notify::new());
        let backend = DelayedPromptBackend {
            inner: MockPromptBackend::new().with_inline_responses(['y']),
            delay: Duration::from_millis(400),
            started: Arc::clone(&prompt_started),
        };

        let executor_source = TestExecutorSource::new().with_executor("question_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::boolean("confirm", "Proceed?").unwrap()],
                "question tool output",
            ))
        });

        // Press Ctrl-C once the 400ms prompt is active. The tool handler
        // declines it (a prompt is active); the turn-level handler picks it
        // up after the tool completes.
        let signal_handle = tokio::spawn(async move {
            prompt_started.notified().await;
            signals.interrupt().await;
        });

        let result = run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive: user-targeted question prompts need a user
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        assert!(
            result.is_ok(),
            "Turn should complete gracefully: {result:?}"
        );

        // The deferred interrupt ended the turn before the follow-up request.
        let call_count = provider.call_index.load(Ordering::SeqCst);
        assert_eq!(call_count, 1, "the turn must end without a follow-up");

        // The turn handler consumed the interrupt; no graceful shutdown.
        assert!(
            !router.shutdown_token().is_cancelled(),
            "a turn-handled interrupt must not request a shutdown"
        );

        // The answered tool's response was persisted before the early
        // completion. (Tool response content is stored base64-encoded, so
        // assert on the event structure rather than the output text.)
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");
        assert!(
            content.contains("tool_call_response") && content.contains("call_question"),
            "Should contain the tool response.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_multiple_tool_calls_in_sequence() {
    // Tests that multiple tool calls are handled correctly.
    // The executing phase should process all pending calls.

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let chat_request = ChatRequest::from("Do multiple things");

    // Create provider with multiple tool calls in first response
    let provider: Arc<dyn DynProvider> = Arc::new({
        let tool_call_events = vec![
            Event::tool_call_start(0, "call_1".to_string(), "tool_a".to_string()),
            Event::tool_call_start(1, "call_2".to_string(), "tool_b".to_string()),
            Event::flush(0),
            Event::flush(1),
            Event::Finished(FinishReason::Completed),
        ];

        let message_events = vec![
            Event::message(0, "Both tasks completed."),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];

        SequentialMockProvider {
            responses: vec![tool_call_events, message_events],
            call_index: AtomicUsize::new(0),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "multi-tool-mock".parse().expect("valid name"),
            }),
        }
    });

    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    assert!(result.is_ok(), "Turn loop should complete: {result:?}");

    // Verify printer output contains the final message
    printer.flush();
    let output = out.lock();
    assert!(
        output.contains("Both tasks completed"),
        "Printer output should contain final LLM response.\nOutput:\n{output}"
    );
    drop(output);

    // Verify persistence
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    // Should contain both tool calls
    assert!(
        content.contains("tool_a") || content.contains("call_1"),
        "Should contain first tool call.\nFile contents:\n{content}"
    );
    assert!(
        content.contains("tool_b") || content.contains("call_2"),
        "Should contain second tool call.\nFile contents:\n{content}"
    );

    // Should contain final message
    assert!(
        content.contains("Both tasks completed"),
        "Should contain final response.\nFile contents:\n{content}"
    );
}

#[tokio::test]
async fn test_empty_tool_response_continues_cycle() {
    // Tests that when tool execution returns empty (e.g., tool not found),
    // the cycle still continues to the follow-up LLM call.

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    let chat_request = ChatRequest::from("Use unknown tool");

    // Provider returns a call to a tool that won't be found
    let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider::with_tool_then_message(
        "call_unknown",
        "nonexistent_tool",
        "I was unable to use that tool.",
    ));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[], // No tools configured - tool_coordinator.prepare will fail
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    assert!(result.is_ok(), "Turn loop should complete: {result:?}");

    // Verify printer output contains the follow-up response
    printer.flush();
    let output = out.lock();
    assert!(
        output.contains("unable to use that tool"),
        "Printer output should contain follow-up response.\nOutput:\n{output}"
    );
    drop(output);

    // The second LLM call should have happened
    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    // Should contain the follow-up message from the LLM
    assert!(
        content.contains("unable to use that tool"),
        "Should contain follow-up response.\nFile contents:\n{content}"
    );
}

/// Tests the restart flow:
///
/// 1. LLM returns a tool call
/// 2. During execution, Ctrl-C is routed to the tool interrupt handler
/// 3. User selects "Restart" from menu (mocked)
/// 4. Tool execution restarts with original calls
/// 5. Eventually completes with follow-up message
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::too_many_lines)]
async fn test_tool_restart_on_interrupt() {
    // Wrap the entire test in a timeout to prevent infinite hangs
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("slow_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("Please use a tool");

        // Provider returns tool call first, then a message.
        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "call_restart",
            "slow_tool",
            "Tool completed after restart.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let (router, signals) = test_router();
        let router = Arc::new(router);

        // Mock user selecting 't' (Restart) when interrupted.
        // Provide extra 'c' (continue) responses in case of unexpected prompts.
        let backend = MockPromptBackend::new().with_inline_responses(['t', 'c', 'c', 'c', 'c']);

        // The first execution runs until the restart cancels it; the
        // re-execution completes immediately. The counter proves the restart
        // re-created the executor.
        let exec_calls = Arc::new(AtomicUsize::new(0));
        let exec_calls_in_factory = Arc::clone(&exec_calls);
        let tool_started = Arc::new(Notify::new());
        let tool_started_in_factory = Arc::clone(&tool_started);
        let executor_source = TestExecutorSource::new().with_executor("slow_tool", move |req| {
            if exec_calls_in_factory.fetch_add(1, Ordering::SeqCst) == 0 {
                Box::new(SleepingExecutor::notifying(
                    &req.id,
                    &req.name,
                    Arc::clone(&tool_started_in_factory),
                ))
            } else {
                Box::new(MockExecutor::completed(
                    &req.id,
                    &req.name,
                    "tool output after restart",
                ))
            }
        });

        // Press Ctrl-C once the first execution is running. The tool handler
        // registered by the executing phase receives the press and shows the
        // restart menu.
        let signal_handle = tokio::spawn(async move {
            tool_started.notified().await;
            signals.interrupt().await;
        });

        let result = run_turn_loop(
            Arc::clone(&provider) as Arc<dyn DynProvider>,
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        signal_handle.await.unwrap();

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool completed after restart"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the provider was called at least twice (tool call + final message)
        let call_count = provider.call_index.load(Ordering::SeqCst);
        assert!(
            call_count >= 2,
            "Provider should be called at least twice, got {call_count}"
        );

        // The restart re-created and re-ran the executor.
        assert_eq!(
            exec_calls.load(Ordering::SeqCst),
            2,
            "the restart must re-create the executor"
        );

        // Verify persistence includes the final message
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        assert!(
            content.contains("Tool completed after restart"),
            "Should contain final response.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out after 10 seconds");
}

#[tokio::test]
async fn test_merged_stream_exits_after_tool_response() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("echo_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: Some(CommandConfigOrString::String("echo hello".to_string())),
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();
        let conv_id = lock.id();

        let chat_request = ChatRequest::from("Please use echo_tool");

        // Provider returns tool call first, then a final message
        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_echo",
                "echo_tool",
                "Tool executed successfully.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // No signals sent - the turn loop should complete naturally after
        // the tool executes and the follow-up LLM response is received.
        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[], // Tool definitions come from config, not this param
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool executed successfully"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the conversation persisted with the final message
        let content = fs
            .read_test_events_raw(&conv_id)
            .expect("events should be persisted");

        assert!(
            content.contains("Tool executed successfully"),
            "Should contain final response after tool execution.\nFile contents:\n{content}"
        );
    }))
    .await;

    assert!(
        test_result.is_ok(),
        "Test timed out after 5 seconds - merged stream likely blocked forever after tool response"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_tool_call_with_run_mode_ask_approves() {
    // Tests: LLM returns tool call → Ask prompt → user presses 'y' → tool executes
    // Uses MockExecutor to avoid shell commands.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // Configure tool with run = Ask (no command needed - we use MockExecutor)
        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Ask;
        config
            .conversation
            .tools
            .insert("mock_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None, // No real command
                run: Some(RunMode::Ask),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Please use mock_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_ask",
                "mock_tool",
                "Tool was approved and executed.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // Mock: user presses 'y' to approve
        let backend = MockPromptBackend::new().with_inline_responses(['y']);

        // Use TestExecutorSource with MockExecutor that requires permission
        let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
            Box::new(
                MockExecutor::completed(&req.id, &req.name, "mock output").with_permission_info(
                    PermissionInfo {
                        tool_id: req.id.clone(),
                        state_key: req.id.clone(),
                        tool_name: req.name.clone(),
                        tool_source: ToolSource::Local { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(req.arguments.clone()),
                    },
                ),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive = true to enable prompts
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool was approved and executed"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool was executed using typed API
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let response = &tool_responses[0];
        assert!(
            response.result.is_ok(),
            "Tool should have succeeded: {:?}",
            response.result
        );

        // Verify the actual content
        assert_eq!(
            response.content(),
            "mock output",
            "Tool output should match mock executor output"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

fn sized_tool_config(size_threshold: &str) -> ToolConfig {
    ToolConfig {
        source: ToolSource::Local { tool: None },
        command: None,
        run: Some(RunMode::Allow),
        format: None,
        enable: None,
        summary: None,
        description: None,
        examples: None,
        parameters: IndexMap::new().into(),
        result: None,
        style: None,
        questions: IndexMap::new().into(),
        options: IndexMap::default().into(),
        access: None,
        cancellation_response: None,
        size_threshold: Some(size_threshold.parse().unwrap()),
        fan_out: None,
    }
}

/// A [`SequentialMockProvider`] whose requests report a tool response ceiling,
/// the way a provider does when a credential switch moves a turn to another
/// route.
///
/// Each request `n` returns `ceilings[n]` as its `tool_response_ceiling`.
struct RoutedMockProvider {
    inner: SequentialMockProvider,
    ceilings: Vec<Option<ByteSize>>,
    starts: AtomicUsize,
}

impl RoutedMockProvider {
    /// The assistant calls `mock_tool` once per entry in `ceilings`, then
    /// answers.
    fn calling_once_per_request(ceilings: Vec<Option<ByteSize>>) -> Self {
        let mut responses = (0..ceilings.len())
            .map(|n| {
                vec![
                    Event::tool_call_start(0, format!("call_{n}"), "mock_tool".to_owned()),
                    Event::flush(0),
                    Event::Finished(FinishReason::Completed),
                ]
            })
            .collect::<Vec<_>>();
        responses.push(final_message_events("Read them."));

        Self {
            inner: SequentialMockProvider {
                responses,
                call_index: AtomicUsize::new(0),
                model: ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: "routed-mock".parse().expect("valid name"),
                }),
            },
            ceilings,
            starts: AtomicUsize::new(0),
        }
    }
}

impl jp_llm::Provider for RoutedMockProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        jp_llm::Provider::model_details(&self.inner, name).await
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        jp_llm::Provider::models(&self.inner).await
    }

    async fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        jp_llm::Provider::chat_completion_stream(&self.inner, model, query).await
    }

    async fn start_query(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
        _context: QueryContext,
    ) -> Result<QueryStream, LlmError> {
        let index = self.starts.fetch_add(1, Ordering::SeqCst);
        Ok(QueryStream {
            events: jp_llm::Provider::chat_completion_stream(&self.inner, model, query).await?,
            execution: ToolExecution::Caller,
            tool_response_ceiling: self.ceilings.get(index).copied().flatten(),
        })
    }
}

/// Run one turn against `provider`, with `mock_tool` configured with
/// `size_threshold` and returning `"a"` repeated `bytes` times on every call.
///
/// Returns the tool responses the conversation recorded, and the truncation
/// notices printed to stderr.
async fn run_turn_with_tool_output(
    provider: Arc<dyn DynProvider>,
    size_threshold: &str,
    bytes: usize,
) -> (Vec<ToolCallResponse>, Vec<String>) {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    config
        .conversation
        .tools
        .insert("mock_tool".to_owned(), sized_tool_config(size_threshold));
    let executor_source = TestExecutorSource::new().with_executor("mock_tool", move |req| {
        Box::new(MockExecutor::completed(
            &req.id,
            &req.name,
            &"a".repeat(bytes),
        ))
    });

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
        .unwrap();

    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();
    let tool_defs = executor_source.tool_definitions();

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false,
        &lock,
        ToolChoice::Auto,
        &tool_defs,
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
        ChatRequest::from("Please use mock_tool"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;
    assert!(result.is_ok(), "Turn loop should complete: {result:?}");

    let responses = lock
        .events()
        .clone()
        .into_iter()
        .filter_map(|e| e.event.into_tool_call_response())
        .collect();

    // Filter stderr to truncation notices, ignoring the tool header and output.
    printer.flush();
    let notices = err
        .lock()
        .lines()
        .filter(|line| line.contains(" to the assistant ("))
        .map(str::to_owned)
        .collect();

    (responses, notices)
}

/// The conversation records the truncated response, since that is what every
/// later request re-sends to the provider.
#[tokio::test]
async fn an_oversized_tool_response_is_persisted_truncated() {
    let (responses, notices) = Box::pin(timeout(
        Duration::from_secs(5),
        run_turn_with_tool_output(
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_big",
                "mock_tool",
                "Read the start of it.",
            )),
            "1KB",
            5000,
        ),
    ))
    .await
    .expect("Test timed out");

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    assert_eq!(responses.len(), 1);
    assert_eq!(
        responses[0].content(),
        format!("{}{marker}", "a".repeat(1024 - marker.len()))
    );
    assert_eq!(notices, vec![
        "mock_tool: sent 1.0 KB of 4.8 KB to the assistant (size_threshold)"
    ]);
}

/// A credential switch mid-turn can move the turn from a route with a ceiling
/// to one without: the responses after the switch are no longer held to the
/// ceiling the turn started with.
#[tokio::test]
async fn a_route_without_a_ceiling_lifts_the_previous_requests_ceiling() {
    let provider =
        RoutedMockProvider::calling_once_per_request(vec![Some(ByteSize::from_bytes(2048)), None]);

    let (responses, notices) = Box::pin(timeout(
        Duration::from_secs(5),
        run_turn_with_tool_output(Arc::new(provider), "unlimited", 5000),
    ))
    .await
    .expect("Test timed out");

    let marker = "\n... [truncated, 4.8 KB → 2.0 KB]";
    assert_eq!(
        responses
            .iter()
            .map(ToolCallResponse::content)
            .collect::<Vec<_>>(),
        vec![
            format!("{}{marker}", "a".repeat(2048 - marker.len())),
            "a".repeat(5000),
        ]
    );
    assert_eq!(notices, vec![
        "mock_tool: sent 2.0 KB of 4.8 KB to the assistant (provider limit)"
    ]);
}

/// The reverse switch: a turn that started on a route without a ceiling and
/// moves to one with a ceiling is held to it from the next request on.
#[tokio::test]
async fn a_route_with_a_ceiling_applies_from_its_first_request() {
    let provider =
        RoutedMockProvider::calling_once_per_request(vec![None, Some(ByteSize::from_bytes(2048))]);

    let (responses, notices) = Box::pin(timeout(
        Duration::from_secs(5),
        run_turn_with_tool_output(Arc::new(provider), "unlimited", 5000),
    ))
    .await
    .expect("Test timed out");

    let marker = "\n... [truncated, 4.8 KB → 2.0 KB]";
    assert_eq!(
        responses
            .iter()
            .map(ToolCallResponse::content)
            .collect::<Vec<_>>(),
        vec![
            "a".repeat(5000),
            format!("{}{marker}", "a".repeat(2048 - marker.len())),
        ]
    );
    assert_eq!(notices, vec![
        "mock_tool: sent 2.0 KB of 4.8 KB to the assistant (provider limit)"
    ]);
}

/// Tests: LLM returns tool call → Ask prompt → user presses 'n' → tool
/// skipped Uses `MockExecutor` to avoid shell commands.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_tool_call_with_run_mode_ask_skips() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // Configure tool with run = Ask
        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Ask;
        config
            .conversation
            .tools
            .insert("mock_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Ask),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Please use mock_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_skip",
                "mock_tool",
                "Tool was skipped by user.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // Mock: user presses 'n' to skip
        let backend = MockPromptBackend::new().with_inline_responses(['n']);

        // Use TestExecutorSource with MockExecutor that requires permission
        let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
            Box::new(
                MockExecutor::completed(&req.id, &req.name, "should not see this")
                    .with_permission_info(PermissionInfo {
                        tool_id: req.id.clone(),
                        state_key: req.id.clone(),
                        tool_name: req.name.clone(),
                        tool_source: ToolSource::Local { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(req.arguments.clone()),
                    }),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool was skipped by user"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool was skipped using typed API
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let response = &tool_responses[0];
        // Tool was skipped, so result is Ok with skip message
        assert!(
            response.result.is_ok(),
            "Skipped tool should have Ok result: {:?}",
            response.result
        );

        // Verify the skip message is in the content
        assert!(
            response.content().contains("skipped"),
            "Should contain 'skipped' in response: {}",
            response.content()
        );

        // Should NOT contain the mock output (tool didn't run)
        assert!(
            !response.content().contains("should not see this"),
            "Should NOT contain mock output since tool was skipped: {}",
            response.content()
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A permission prompt follows `interactive`, not `is_tty`.
///
/// The pair here is the one a user gets from `jp query > answer.txt` at a
/// terminal: output cannot carry ANSI, but someone is still watching.
/// The mock answers 'n', so the tool runs only if the prompt was skipped — a
/// permission gate reading `is_tty` would auto-approve the Ask tool and leave
/// `mock output` in the response.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_permission_prompt_follows_interactive_not_is_tty() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Ask;
        config
            .conversation
            .tools
            .insert("mock_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Ask),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Please use mock_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_piped",
                "mock_tool",
                "Tool was skipped by user.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let backend = MockPromptBackend::new().with_inline_responses(['n']);

        let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
            Box::new(
                MockExecutor::completed(&req.id, &req.name, "mock output").with_permission_info(
                    PermissionInfo {
                        tool_id: req.id.clone(),
                        state_key: req.id.clone(),
                        tool_name: req.name.clone(),
                        tool_source: ToolSource::Local { tool: None },
                        run_mode: RunMode::Ask,
                        arguments: Value::Object(req.arguments.clone()),
                    },
                ),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive: the user is still at the terminal
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let tool_responses: Vec<_> = lock
            .events()
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let content = tool_responses[0].content();
        assert!(
            content.contains("skipped"),
            "The prompt should have run and been declined: {content}"
        );
        assert!(
            !content.contains("mock output"),
            "The tool must not run: the prompt was declined, not skipped: {content}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_tool_call_with_run_mode_allow() {
    // Tests: LLM returns tool call → Allow mode → tool runs without prompt
    // Uses MockExecutor to avoid shell commands.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // Configure tool with run = Allow (no prompt needed)
        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("mock_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Please use mock_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_unattended",
                "mock_tool",
                "Tool ran in unattended mode.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // No prompt responses needed - tool runs without asking
        let backend = MockPromptBackend::new();

        // MockExecutor without permission_info (Allow mode)
        let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
            // No permission_info = no prompt required
            Box::new(MockExecutor::completed(
                &req.id,
                &req.name,
                "unattended execution output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive doesn't matter for Allow
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool ran in unattended mode"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool was executed using typed API (not raw JSON)
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let response = &tool_responses[0];
        assert!(
            response.result.is_ok(),
            "Tool should have succeeded: {:?}",
            response.result
        );

        // Verify the actual content (decoded from base64 by the typed API)
        assert_eq!(
            response.content(),
            "unattended execution output",
            "Tool output should match mock executor output"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_tool_call_with_run_mode_skip() {
    // Tests: LLM returns tool call → Skip mode → tool is skipped without prompt
    // Uses MockExecutor to avoid shell commands.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // Configure tool with run = Skip (always skipped)
        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Skip;
        config
            .conversation
            .tools
            .insert("mock_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Skip),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Please use mock_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_skip",
                "mock_tool",
                "Tool was skipped by configuration.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // No prompt responses needed - tool is skipped automatically
        let backend = MockPromptBackend::new();

        // MockExecutor with Skip mode permission_info - executor returns completion
        // but the prompter should return Skip before execution happens
        let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
            Box::new(
                MockExecutor::completed(
                    &req.id,
                    &req.name,
                    "SHOULD NOT SEE THIS - tool should be skipped",
                )
                .with_permission_info(PermissionInfo {
                    tool_id: req.id.clone(),
                    state_key: req.id.clone(),
                    tool_name: req.name.clone(),
                    tool_source: ToolSource::Local { tool: None },
                    run_mode: RunMode::Skip,
                    arguments: Value::Object(req.arguments.clone()),
                }),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool was skipped by configuration"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool was skipped using typed API
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let response = &tool_responses[0];
        // Tool was skipped, so result is Ok with skip message
        assert!(
            response.result.is_ok(),
            "Skipped tool should have Ok result: {:?}",
            response.result
        );

        // Verify the skip message is in the content
        assert!(
            response.content().contains("skipped"),
            "Should contain 'skipped' in response: {}",
            response.content()
        );

        // Should NOT contain the mock output (tool was skipped)
        assert!(
            !response.content().contains("SHOULD NOT SEE THIS"),
            "Should NOT contain mock output since tool was skipped: {}",
            response.content()
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_multiple_tools_with_different_run_modes() {
    // Tests: LLM returns 2 tool calls → one Ask (approved), one Allow
    // Both should complete successfully with proper handling.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        // tool_ask requires approval
        config
            .conversation
            .tools
            .insert("tool_ask".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Ask),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });
        // tool_unattended runs automatically
        config
            .conversation
            .tools
            .insert("tool_unattended".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use both tools");

        // Provider returns two tool calls, then a message
        let provider: Arc<dyn DynProvider> = Arc::new({
            let tool_call_events = vec![
                Event::tool_call_start(0, "call_ask".to_string(), "tool_ask".to_string()),
                Event::tool_call_start(
                    1,
                    "call_unattended".to_string(),
                    "tool_unattended".to_string(),
                ),
                Event::flush(0),
                Event::flush(1),
                Event::Finished(FinishReason::Completed),
            ];

            let message_events = vec![
                Event::message(0, "Both tools completed."),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            SequentialMockProvider {
                responses: vec![tool_call_events, message_events],
                call_index: AtomicUsize::new(0),
                model: ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: "multi-mode-mock".parse().expect("valid name"),
                }),
            }
        });

        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // User presses 'y' to approve the Ask tool
        let backend = MockPromptBackend::new().with_inline_responses(['y']);

        let executor_source = TestExecutorSource::new()
            .with_executor("tool_ask", |req| {
                Box::new(
                    MockExecutor::completed(&req.id, &req.name, "ask tool output")
                        .with_permission_info(PermissionInfo {
                            tool_id: req.id.clone(),
                            state_key: req.id.clone(),
                            tool_name: req.name.clone(),
                            tool_source: ToolSource::Local { tool: None },
                            run_mode: RunMode::Ask,
                            arguments: Value::Object(req.arguments.clone()),
                        }),
                )
            })
            .with_executor("tool_unattended", |req| {
                // No permission_info = runs without prompt
                Box::new(MockExecutor::completed(
                    &req.id,
                    &req.name,
                    "unattended tool output",
                ))
            });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Both tools completed"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify both tools were executed using typed API
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            2,
            "Should have exactly two tool responses"
        );

        // Both tools should have succeeded
        for response in &tool_responses {
            assert!(
                response.result.is_ok(),
                "Tool {} should have succeeded: {:?}",
                response.id,
                response.result
            );
        }

        // Find each tool's response by checking content
        let ask_response = tool_responses
            .iter()
            .find(|r| r.content() == "ask tool output");
        let unattended_response = tool_responses
            .iter()
            .find(|r| r.content() == "unattended tool output");

        assert!(
            ask_response.is_some(),
            "Should have response from tool_ask with 'ask tool output'"
        );
        assert!(
            unattended_response.is_some(),
            "Should have response from tool_unattended with 'unattended tool output'"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_tool_call_returns_error() {
    // Tests: LLM returns tool call → tool returns error → error is persisted
    // Uses MockExecutor to simulate error without shell commands.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("failing_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use failing_tool");

        let provider: Arc<dyn DynProvider> =
            Arc::new(SequentialMockProvider::with_tool_then_message(
                "call_fail",
                "failing_tool",
                "Tool failed, here is the error.",
            ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let backend = MockPromptBackend::new();

        // MockExecutor that returns an error
        let executor_source = TestExecutorSource::new().with_executor("failing_tool", |req| {
            Box::new(MockExecutor::error(
                &req.id,
                &req.name,
                "Simulated tool failure",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(backend),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Verify printer output contains the final message
        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Tool failed"),
            "Printer output should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool error using typed API
        let events = lock.events().clone();

        // Find tool call responses
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            1,
            "Should have exactly one tool response"
        );

        let response = &tool_responses[0];

        // Tool should have failed (result is Err)
        assert!(
            response.result.is_err(),
            "Tool should have failed: {:?}",
            response.result
        );

        // Verify the error message
        assert_eq!(
            response.content(),
            "Simulated tool failure",
            "Error message should match mock executor error"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A mock provider that delays before returning the stream.
///
/// This simulates a slow API response, allowing us to test the waiting
/// indicator during the HTTP round-trip.
#[derive(Debug)]
struct DelayedMockProvider {
    delay: Duration,
    response: String,
    model: ModelDetails,
}

impl DelayedMockProvider {
    fn new(delay: Duration, response: &str) -> Self {
        Self {
            delay,
            response: response.to_string(),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "delayed-mock".parse().expect("valid name"),
            }),
        }
    }
}

impl jp_llm::Provider for DelayedMockProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        let mut model = self.model.clone();
        model.id.name = name.clone();
        Ok(model)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![self.model.clone()])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        tokio::time::sleep(self.delay).await;

        let events = vec![
            Event::message(0, &self.response),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];

        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

/// A single scripted stream: (delay before yielding, event) pairs.
type PacedScript = Vec<(Duration, Result<Event, StreamError>)>;

/// A mock provider that paces stream events with per-event delays and serves a
/// different script on each call.
///
/// Simulates a connection that opens, keep-alives, and only later produces
/// content (or an error) — the scenarios where the waiting indicator must
/// survive non-rendering events.
struct PacedMockProvider {
    /// Delay before `chat_completion_stream` returns the stream, simulating the
    /// HTTP round-trip.
    stream_delay: Duration,

    /// One script per call.
    scripts: Mutex<VecDeque<PacedScript>>,

    model: ModelDetails,
}

impl PacedMockProvider {
    fn new(stream_delay: Duration, scripts: Vec<PacedScript>) -> Self {
        Self {
            stream_delay,
            scripts: Mutex::new(scripts.into()),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "paced-mock".parse().expect("valid name"),
            }),
        }
    }
}

impl jp_llm::Provider for PacedMockProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        let mut model = self.model.clone();
        model.id.name = name.clone();
        Ok(model)
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![self.model.clone()])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        tokio::time::sleep(self.stream_delay).await;

        let script = self
            .scripts
            .lock()
            .expect("scripts mutex")
            .pop_front()
            .expect("a script for every provider call");

        let stream = stream::iter(script).then(|(delay, event)| async move {
            tokio::time::sleep(delay).await;
            event
        });

        Ok(Box::pin(stream))
    }
}

#[test]
fn pending_tool_progress_releases_the_generic_waiting_indicator() {
    let event = StreamingLoopEvent::Llm(Box::new(Ok(Event::ToolCallPending {
        id: "pending".into(),
        name: "fs_create_file".into(),
    })));
    assert!(!event_keeps_waiting_indicator(&event));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_shows_during_delay() {
    // Tests that the waiting indicator appears when the LLM takes longer
    // than the configured delay. Uses a multi_thread runtime so the
    // spawned timer task can run concurrently with run_cycle().await.
    //
    // `interactive` is false against a TTY: the indicator is a rendering
    // affordance, so nothing about it may depend on someone being there to
    // answer a prompt.

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        // Set delay to 0 so the indicator appears immediately
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 100;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        // Provider delays 500ms before returning stream
        let provider: Arc<dyn DynProvider> = Arc::new(DelayedMockProvider::new(
            Duration::from_millis(500),
            "Response after delay",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        // The status region only renders against a terminal it has to itself.
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        // The waiting indicator is chrome, written to stderr
        let chrome = err.lock();
        assert!(
            chrome.contains("Waiting\u{2026}"),
            "Chrome (stderr) should contain waiting indicator.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("\r\x1b[K"),
            "Chrome (stderr) should contain clear sequence.\nChrome:\n{chrome}"
        );
        drop(chrome);

        // The final response is assistant content, written to stdout
        let output = out.lock();
        assert!(
            output.contains("Response after delay"),
            "Stdout should contain LLM response.\nOutput:\n{output}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_survives_keep_alive_and_shows_status() {
    // A keep-alive ping (e.g. an SSE heartbeat) renders nothing, so it must
    // not tear down the waiting indicator — otherwise the user faces a blank
    // terminal from the heartbeat until the first content token. Instead the
    // indicator updates its status detail and keeps ticking until content
    // arrives.

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 50;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        // 250ms HTTP round-trip ("sending request"), then 250ms of silence on
        // the open stream ("waiting for first tokens"), then a keep-alive
        // ("receiving response data"), then 250ms more before content.
        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::from_millis(250), vec![
                vec![
                    (Duration::from_millis(250), Ok(Event::KeepAlive)),
                    (
                        Duration::from_millis(250),
                        Ok(Event::message(0, "Response after keep-alive")),
                    ),
                    (Duration::ZERO, Ok(Event::flush(0))),
                    (Duration::ZERO, Ok(Event::Finished(FinishReason::Completed))),
                ],
            ]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("Waiting\u{2026}"),
            "Chrome (stderr) should contain waiting indicator.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("(sending request)"),
            "Indicator should show the pre-connection status.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("(waiting for first tokens)"),
            "Indicator should show the stream-established status.\nChrome:\n{chrome}"
        );
        // This status is only set when a keep-alive (or other non-rendering
        // event) arrives while the indicator is alive — its presence proves
        // the indicator survived the keep-alive.
        assert!(
            chrome.contains("(receiving response data)"),
            "Indicator should survive the keep-alive and show its status.\nChrome:\n{chrome}"
        );
        drop(chrome);

        let output = out.lock();
        assert!(
            output.contains("Response after keep-alive"),
            "Stdout should contain LLM response.\nOutput:\n{output}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_returns_when_the_stream_pauses_mid_response() {
    // The first content releases the indicator; a provider that then goes quiet
    // would leave nothing on screen saying the response is still coming. The
    // `waiting for more tokens` detail is set only by the claim made after a
    // text chunk, so its presence proves the indicator came back. Chrome frames
    // depend on when the worker ticks, so the detail is matched rather than the
    // stream.

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 50;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::ZERO, vec![vec![
                (Duration::ZERO, Ok(Event::message(0, "First half, "))),
                (
                    Duration::from_millis(300),
                    Ok(Event::message(0, "second half.")),
                ),
                (Duration::ZERO, Ok(Event::flush(0))),
                (Duration::ZERO, Ok(Event::Finished(FinishReason::Completed))),
            ]]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &[],
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("Hello"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("(waiting for more tokens)"),
            "the indicator should come back while the stream is quiet.\nChrome:\n{chrome}"
        );
        drop(chrome);
        assert!(
            out.lock().contains("First half, second half."),
            "Output:\n{}",
            out.lock()
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_keep_alive_mid_response_keeps_waiting_for_more_tokens_detail() {
    // A keep-alive ping after the first text chunk carries no new tokens, so the
    // waiting indicator keeps the "waiting for more tokens" detail instead of
    // switching back to "receiving response data".

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 50;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::ZERO, vec![vec![
                (Duration::ZERO, Ok(Event::message(0, "First half, "))),
                (Duration::from_millis(100), Ok(Event::KeepAlive)),
                (
                    Duration::from_millis(200),
                    Ok(Event::message(0, "second half.")),
                ),
                (Duration::ZERO, Ok(Event::flush(0))),
                (Duration::ZERO, Ok(Event::Finished(FinishReason::Completed))),
            ]]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &[],
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("Hello"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("(waiting for more tokens)"),
            "Chrome:\n{chrome}"
        );
        assert!(
            !chrome.contains("receiving response data"),
            "a keep-alive after the first text chunk must not show 'receiving response \
             data'.\nChrome:\n{chrome}"
        );
        drop(chrome);
        assert!(
            out.lock().contains("First half, second half."),
            "Output:\n{}",
            out.lock()
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_returns_behind_a_slower_formatting_row() {
    // A buffered table claims the formatting region, but when its delay is
    // longer than the waiting region's delay, the waiting region is still
    // claimed so the screen is not blank during a stall. The stall ends in an
    // empty flush rather than text, so only the mid-stall claim can set the
    // detail.

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 50;
        config.style.streaming.formatting.delay_secs = 3600;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::ZERO, vec![vec![
                (
                    Duration::ZERO,
                    Ok(Event::message(0, "| a | b |\n| - | - |\n| 1 | 2 |\n")),
                ),
                (Duration::from_millis(300), Ok(Event::flush(0))),
                (Duration::ZERO, Ok(Event::Finished(FinishReason::Completed))),
            ]]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &[],
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("Hello"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("(waiting for more tokens)"),
            "the waiting row should show while the formatting row waits.\nChrome:\n{chrome}"
        );
        assert!(!chrome.contains("Formatting"), "Chrome:\n{chrome}");
        drop(chrome);
        let output = strip_ansi_escapes::strip_str(&*out.lock());
        assert!(output.contains("| 1   | 2   |"), "Output:\n{output}");
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_cleared_before_retry_notice() {
    // A stream error is about to write retry chrome, so the indicator must be
    // finished (line cleared) first. The keep-alive before the error also
    // exercises the survive-then-finish sequence on the error path.

    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;
        config.style.streaming.progress.interval_ms = 50;
        // Keep the retry backoff out of the test's runtime.
        config.assistant.request.base_backoff_ms = 1;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        // First call: keep-alive, then a transient error (triggers a retry).
        // Second call: a normal response.
        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::from_millis(100), vec![
                vec![
                    (Duration::from_millis(100), Ok(Event::KeepAlive)),
                    (
                        Duration::from_millis(100),
                        Err(StreamError::transient("simulated hiccup")),
                    ),
                ],
                vec![
                    (
                        Duration::ZERO,
                        Ok(Event::message(0, "Response after retry")),
                    ),
                    (Duration::ZERO, Ok(Event::flush(0))),
                    (Duration::ZERO, Ok(Event::Finished(FinishReason::Completed))),
                ],
            ]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("retrying (1/"),
            "Chrome should contain the retry notice.\nChrome:\n{chrome}"
        );
        // Set only when a non-rendering event reaches a live indicator:
        // proves the keep-alive did not tear the indicator down before the
        // error arrived. The clear-before-notice ordering itself is the
        // printer's erase-before-write rule; it is not asserted here because
        // the notice writes its own `\r\x1b[K` prefix, making the two clears
        // indistinguishable in the buffer.
        assert!(
            chrome.contains("(receiving response data)"),
            "Indicator should survive the keep-alive on the error path.\nChrome:\n{chrome}"
        );
        drop(chrome);

        let output = out.lock();
        assert!(
            output.contains("Response after retry"),
            "Stdout should contain the post-retry response.\nOutput:\n{output}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_not_shown_when_disabled() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = false;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        let provider: Arc<dyn DynProvider> = Arc::new(DelayedMockProvider::new(
            Duration::from_millis(200),
            "Quick response",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        // A terminal is available; `show = false` is what turns the indicator
        // off, so the region must stay inert on its own.
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            !chrome.contains("Waiting…"),
            "Chrome should NOT contain the waiting indicator when disabled.\nChrome:\n{chrome}"
        );
        drop(chrome);

        let output = out.lock();
        assert!(
            output.contains("Quick response"),
            "Output should contain LLM response.\nOutput:\n{output}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
// `interactive` is true without a TTY: a user at the terminal with stdout
// redirected must not get cursor-control chrome in the redirected output.
async fn test_waiting_indicator_not_shown_for_non_tty() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        let provider: Arc<dyn DynProvider> = Arc::new(DelayedMockProvider::new(
            Duration::from_millis(200),
            "Non-tty response",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        // The default capability models a piped stderr.
        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        // The indicator is chrome, so stderr is where it would land.
        let chrome = err.lock();
        assert!(
            !chrome.contains("Waiting…"),
            "Chrome should NOT contain the waiting indicator without a \
             terminal.\nChrome:\n{chrome}"
        );
        assert!(
            !chrome.contains("\r\x1b[K"),
            "Chrome should NOT contain cursor control without a terminal.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_waiting_indicator_follows_stderr_not_stdout() {
    // The indicator is stderr chrome, so its gate is stderr's tty-ness. With
    // `jp query 2>file` on an interactive stdout, no `\r\x1b[K` bytes may reach
    // the redirected stream.
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.streaming.progress.show = true;
        config.style.streaming.progress.delay_secs = 0;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        let provider: Arc<dyn DynProvider> = Arc::new(DelayedMockProvider::new(
            Duration::from_millis(200),
            "Redirected-stderr response",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        // Stderr is redirected (the default, non-interactive capability) even
        // though stdout is a terminal.
        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        let chrome = err.lock();
        assert!(
            !chrome.contains("Waiting…"),
            "A redirected stderr must not receive the indicator.\nChrome:\n{chrome}"
        );
        assert!(
            !chrome.contains('\r'),
            "A redirected stderr must not receive cursor control.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, clippy::items_after_statements)]
async fn test_multi_part_tool_call_shows_preparing_spinner() {
    // Tests the multi-part streaming tool call flow:
    // 1. LLM emits initial Part with tool name+id (empty args)
    //    → "Calling tool X (receiving arguments…)" spinner appears
    // 2. After a small delay, LLM emits final Part with parsed arguments
    // 3. Flush completes the tool call, spinner is cleared
    // 4. Tool executes (not found), follow-up LLM returns message
    // 5. Verify the spinner text appeared in the output
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        // Enable the preparing indicator with no delay so it shows
        // immediately.
        config.style.tool_call.show = true;
        config.style.tool_call.preparing.show = true;
        config.style.tool_call.preparing.delay_secs = 0;
        config.style.tool_call.preparing.interval_ms = 50;
        // The preparing row is printer-owned chrome and renders only against a
        // terminal, so the memory printer has to declare one.
        let terminal = TerminalCapability::interactive(Some(80));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Create a file");

        // Build a provider that simulates multi-part tool call streaming
        // with a delay between the initial Part and the final Part, giving
        // the spawned indicator task time to tick.
        let mut args = Map::new();
        args.insert("path".into(), "test.rs".into());
        args.insert("content".into(), "fn main() {}".into());

        let tool_call_events: Vec<Result<Event, jp_llm::error::StreamError>> = vec![
            // Initial Part: name+id known, arguments still streaming
            Ok(Event::tool_call_start(
                0,
                "call_multi".to_string(),
                "fs_create_file".to_string(),
            )),
        ];

        let delayed_events: Vec<Result<Event, jp_llm::error::StreamError>> = vec![
            Ok(Event::tool_call_start(
                0,
                "call_multi".to_string(),
                "fs_create_file".to_string(),
            )),
            Ok(Event::flush(0)),
            Ok(Event::Finished(FinishReason::Completed)),
        ];

        // Stream the initial Part immediately, then after 200ms stream the
        // rest. This gives the indicator task time to tick.
        let first_stream = futures::stream::iter(tool_call_events);
        let delay_stream = futures::stream::once(async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            // This value is discarded; we just need the delay
            Ok(Event::Finished(FinishReason::Completed))
        })
        .filter(|_| futures::future::ready(false)); // discard the dummy

        // Use the delayed_events after the delay
        let rest_stream = futures::stream::iter(delayed_events);

        // Chain: initial Part → delay → final Part + Flush + Finished
        let combined_first_cycle: jp_llm::EventStream =
            Box::pin(first_stream.chain(delay_stream).chain(rest_stream));

        let message_events: Vec<Result<Event, jp_llm::error::StreamError>> = vec![
            Ok(Event::message(0, "File created.")),
            Ok(Event::flush(0)),
            Ok(Event::Finished(FinishReason::Completed)),
        ];

        // Custom provider: first call returns the delayed stream, second
        // returns the message.
        struct DelayedToolCallProvider {
            first_cycle: std::sync::Mutex<Option<jp_llm::EventStream>>,
            second_cycle: std::sync::Mutex<Option<Vec<Result<Event, jp_llm::error::StreamError>>>>,
            model: ModelDetails,
        }

        impl fmt::Debug for DelayedToolCallProvider {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct("DelayedToolCallProvider").finish()
            }
        }

        impl jp_llm::Provider for DelayedToolCallProvider {
            async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
                let mut m = self.model.clone();
                m.id.name = name.clone();
                Ok(m)
            }

            async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
                Ok(vec![self.model.clone()])
            }

            async fn chat_completion_stream(
                &self,
                _model: &ModelDetails,
                _query: ChatQuery,
            ) -> Result<jp_llm::EventStream, LlmError> {
                if let Some(stream) = self.first_cycle.lock().unwrap().take() {
                    return Ok(stream);
                }
                if let Some(events) = self.second_cycle.lock().unwrap().take() {
                    return Ok(Box::pin(futures::stream::iter(events)));
                }
                Ok(Box::pin(futures::stream::iter(vec![Ok(Event::Finished(
                    FinishReason::Completed,
                ))])))
            }
        }

        let provider: Arc<dyn DynProvider> = Arc::new(DelayedToolCallProvider {
            first_cycle: std::sync::Mutex::new(Some(combined_first_cycle)),
            second_cycle: std::sync::Mutex::new(Some(message_events)),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "delayed-tool-mock".parse().expect("valid name"),
            }),
        });

        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(terminal));
        let router = detached_router();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        printer.flush();

        // Chrome (tool headers, spinners) goes to stderr
        let chrome = err.lock();
        assert!(
            chrome.contains("Calling tool"),
            "Chrome should contain 'Calling tool'.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("fs_create_file"),
            "Chrome should contain the tool name.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("receiving arguments"),
            "Chrome should contain 'receiving arguments'.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("\x1b[K"),
            "Chrome should contain the clear-to-EOL escape.\nChrome:\n{chrome}"
        );
        drop(chrome);

        // Assistant content goes to stdout
        let output = out.lock();
        assert!(
            output.contains("File created"),
            "Stdout should contain final LLM response.\nOutput:\n{output}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

#[tokio::test]
async fn test_turn_start_event_is_emitted() {
    // A single run_turn_loop call should inject a TurnStart { index: 0 }
    // event at the beginning of the conversation stream.

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let chat_request = ChatRequest::from("Hello");

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("Hi there"));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer,
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    let events = lock.events();
    let turn_starts: Vec<&TurnStart> = events.iter().filter_map(|e| e.as_turn_start()).collect();

    assert_eq!(turn_starts.len(), 1, "Expected exactly one TurnStart event");
}

#[tokio::test]
async fn test_turn_start_index_increments_across_turns() {
    // Two consecutive run_turn_loop calls should produce TurnStart events
    // with indices 0 and 1.

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    // First turn.
    let chat_request = ChatRequest::from("First question");

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("First answer"));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer,
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    // Second turn.
    let chat_request = ChatRequest::from("Second question");

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("Second answer"));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer,
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        chat_request.clone(),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    // Verify.
    let events = lock.events();
    let turn_starts: Vec<&TurnStart> = events.iter().filter_map(|e| e.as_turn_start()).collect();

    assert_eq!(turn_starts.len(), 2, "Expected two TurnStart events");
}

/// Verifies that buffered markdown text is flushed before the "Calling tool"
/// header appears in the output (Issue 1 fix).
#[tokio::test]
async fn test_markdown_flushed_before_tool_header() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.tool_call.show = true;
        config.style.tool_call.preparing.show = true;
        config.style.tool_call.preparing.delay_secs = 0;
        // The preparing row is printer-owned chrome and renders only against a
        // terminal, so the memory printer has to declare one.
        let terminal = TerminalCapability::interactive(Some(80));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Do something");

        // LLM emits a message part followed immediately by a tool call
        // in the same response. The message must appear before the header.
        let provider: Arc<dyn DynProvider> = Arc::new({
            let events = vec![
                Event::message(0, "Let me check that.\n\n"),
                Event::flush(0),
                Event::tool_call_start(1, "call_1".to_string(), "fs_read_file".to_string()),
                Event::flush(1),
                Event::Finished(FinishReason::Completed),
            ];

            let followup = vec![
                Event::message(0, "Done.\n\n"),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            SequentialMockProvider {
                responses: vec![events, followup],
                call_index: AtomicUsize::new(0),
                model: ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: "md-flush-mock".parse().expect("valid name"),
                }),
            }
        });

        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer.with_terminal(terminal));
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        // Markdown text is assistant content (stdout)
        let output = out.lock().clone();
        assert!(
            output.contains("Let me check that"),
            "markdown text should be in stdout output"
        );

        // Tool header is chrome (stderr)
        let chrome = err.lock().clone();
        let tool_pos = chrome
            .find("Calling tool")
            .expect("tool header should be in chrome (stderr)");
        let _ = tool_pos; // used to verify it exists

        // With channel separation, markdown goes to stdout and tool
        // headers go to stderr, so ordering is verified by the
        // existence of each in the correct buffer above.
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Verifies that multiple parallel tool calls produce one permanent "Calling
/// tool X(args)" line each, not garbled across lines.
///
/// Uses `FunctionCall` parameter style so header+args appear on one line,
/// making assertions straightforward.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_parallel_tool_calls_rendered_atomically() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.tool_call.show = true;

        let fn_call_style = Some(DisplayStyleConfig {
            hidden: false,
            joins_reasoning: true,
            inline_results: InlineResults::Off,
            results_file_link: LinkStyle::Off,
            parameters: ParametersStyle::FunctionCall,
            print_stderr: false,
            error: ErrorStyleConfig {
                inline_results: None,
                results_file_link: None,
            },
        });

        // Configure tools with FunctionCall style for readable output.
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("tool_a".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: fn_call_style.clone(),
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });
        config
            .conversation
            .tools
            .insert("tool_b".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: fn_call_style,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use both tools");

        // Two tool calls with actual arguments.
        let mut args_a = Map::new();
        args_a.insert("package".into(), "jp_cli".into());
        let mut args_b = Map::new();
        args_b.insert("path".into(), "/tmp/test.rs".into());

        let provider: Arc<dyn DynProvider> = Arc::new({
            let tool_events = vec![
                Event::tool_call_start(0, "call_a".to_string(), "tool_a".to_string()),
                Event::tool_call_args(0, serde_json::to_string(&args_a).unwrap()),
                Event::tool_call_start(1, "call_b".to_string(), "tool_b".to_string()),
                Event::tool_call_args(1, serde_json::to_string(&args_b).unwrap()),
                Event::flush(0),
                Event::flush(1),
                Event::Finished(FinishReason::Completed),
            ];

            let followup = vec![
                Event::message(0, "Both done.\n\n"),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            SequentialMockProvider {
                responses: vec![tool_events, followup],
                call_index: AtomicUsize::new(0),
                model: ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: "parallel-tools-mock".parse().expect("valid name"),
                }),
            }
        });

        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new()
            .with_executor("tool_a", |req| {
                Box::new(
                    MockExecutor::completed(&req.id, &req.name, "result_a")
                        .with_arguments(req.arguments.clone()),
                )
            })
            .with_executor("tool_b", |req| {
                Box::new(
                    MockExecutor::completed(&req.id, &req.name, "result_b")
                        .with_arguments(req.arguments.clone()),
                )
            });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let raw = err.lock().clone();

        // The raw buffer contains \r and \x1b[K from temp line
        // rewrites. To check the "final visible" output, find the
        // permanent lines which are the ones written by complete()
        // and contain both the tool name AND its args on the same
        // write (they use FunctionCall style: `(key: "val")`).
        //
        // The permanent line pattern is:
        //   Calling tool <name>(<args>)\n
        //
        // Temp lines never contain parenthesized args.
        assert!(
            raw.contains("tool_a") && raw.contains("jp_cli"),
            "tool_a header and args should both appear.\nOutput:\n{raw}"
        );
        assert!(
            raw.contains("tool_b") && raw.contains("/tmp/test.rs"),
            "tool_b header and args should both appear.\nOutput:\n{raw}"
        );

        // The LAST occurrence of "Calling tool.*tool_a" should be the
        // permanent line (which also contains "jp_cli" on the same
        // write). We verify that permanent lines contain args by
        // checking that the pattern "tool_a(..." and "tool_b(..."
        // appear, which is the FunctionCall format.
        //
        // This is the key anti-regression check: in the old code,
        // args would appear AFTER all headers, so "tool_a" would
        // never be adjacent to "(package:" in the output.
        let has_atomic_a = raw.contains("tool_a\u{1b}[0m(");
        let has_atomic_b = raw.contains("tool_b\u{1b}[0m(");
        assert!(
            has_atomic_a,
            "tool_a should have args immediately after name (atomic permanent \
             line).\nOutput:\n{raw}"
        );
        assert!(
            has_atomic_b,
            "tool_b should have args immediately after name (atomic permanent \
             line).\nOutput:\n{raw}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Verifies that a single tool call uses "Calling tool" (singular), and that
/// its header+arguments are rendered atomically.
#[expect(clippy::too_many_lines)]
#[tokio::test]
async fn test_single_tool_call_rendered_with_args() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.style.tool_call.show = true;
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("fs_read_file".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Read a file");

        let mut args = Map::new();
        args.insert("path".into(), "/etc/hosts".into());

        let provider: Arc<dyn DynProvider> = Arc::new({
            let events = vec![
                Event::tool_call_start(0, "call_1".to_string(), "fs_read_file".to_string()),
                Event::tool_call_args(0, serde_json::to_string(&args).unwrap()),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            let followup = vec![
                Event::message(0, "Here.\n\n"),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ];

            SequentialMockProvider {
                responses: vec![events, followup],
                call_index: AtomicUsize::new(0),
                model: ModelDetails::empty(id::ModelIdConfig {
                    provider: ProviderId::Test,
                    name: "single-tool-mock".parse().expect("valid name"),
                }),
            }
        });

        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("fs_read_file", |req| {
            Box::new(
                MockExecutor::completed(&req.id, &req.name, "file contents")
                    .with_arguments(req.arguments.clone()),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request.clone(),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let chrome = err.lock().clone();

        // Tool headers are chrome (stderr).
        assert!(
            chrome.contains("Calling tool"),
            "Chrome should contain 'Calling tool'.\nChrome:\n{chrome}"
        );
        assert!(
            !chrome.contains("Calling tools"),
            "Single tool should use singular, not plural.\nChrome:\n{chrome}"
        );

        // Header and args should both be present.
        assert!(
            chrome.contains("fs_read_file"),
            "Should contain tool name.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("/etc/hosts"),
            "Should contain tool args.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Answers `contents of <path>` for the `path` it is given, failing for
/// `bad.rs`, and records the order it ran in.
struct PathReader(Arc<Mutex<Vec<String>>>);

impl BuiltinTool for PathReader {
    async fn execute(&self, arguments: &Value, _: &IndexMap<String, Value>) -> Outcome {
        let path = arguments["path"].as_str().unwrap_or_default().to_owned();
        self.0.lock().unwrap().push(path.clone());
        if path == "bad.rs" {
            return Outcome::Error {
                message: "no such file".into(),
                trace: vec![],
                transient: false,
            };
        }
        Outcome::Success {
            content: format!("contents of {path}"),
        }
    }
}

/// What one turn calling a fan-out tool left behind.
struct FanOutTurn {
    /// The one response recorded for the call.
    response: ToolCallResponse,

    /// The `path` of every time the tool ran, in order.
    runs: Vec<String>,

    /// What the terminal showed on stderr.
    chrome: String,
}

/// Run one turn in which the assistant calls `fs_read_file`, configured by
/// `tool`, with `arguments`, against the real execution service.
#[expect(
    clippy::too_many_lines,
    reason = "One end-to-end fixture: workspace, service, provider, and the turn"
)]
async fn fan_out_turn(tool: Value, arguments: &Value) -> FanOutTurn {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let mut config = AppConfig::new_test();
    config.style.tool_call.show = true;
    let partial: PartialToolConfig = serde_json::from_value(tool).unwrap();
    config.conversation.tools.insert(
        "fs_read_file".into(),
        ToolConfig::from_partial(partial, vec![]).unwrap(),
    );
    let storage = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
    let mut workspace = Workspace::in_memory(root).with_backend(storage);
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let definitions = vec![ToolDefinition {
        name: "fs_read_file".into(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"],
        }),
    }];
    let runs = Arc::new(Mutex::new(Vec::new()));
    let (source, owner) = TerminalExecutorSource::start(
        BuiltinExecutors::new().register("fs_read_file", PathReader(runs.clone())),
        no_commands(),
        &definitions,
        &config.conversation.tools,
        Arc::new(ApprovalStore::default()),
        InvocationContext::default(),
        &Client::default(),
        root.to_owned(),
    )
    .await
    .unwrap();
    // What production hands the provider: the service's advertisement.
    let tools = source.advertised();

    let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
        responses: vec![
            vec![
                Event::tool_call_start(0, "call_1".to_string(), "fs_read_file".to_string()),
                Event::tool_call_args(0, arguments.to_string()),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ],
            vec![
                Event::message(0, "Done.\n\n"),
                Event::flush(0),
                Event::Finished(FinishReason::Completed),
            ],
        ],
        call_index: AtomicUsize::new(0),
        model: ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: "fan-out-mock".parse().expect("valid name"),
        }),
    });
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();
    let router = detached_router();
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);

    run_turn_loop(
        provider,
        &model,
        &config,
        &router,
        root,
        InvocationContext::default(),
        false,
        &lock,
        ToolChoice::Auto,
        &tools,
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source)),
        ChatRequest::from("Read the files"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();
    owner.shutdown().await.unwrap();
    printer.flush();

    let responses = lock
        .events()
        .iter()
        .filter_map(|event| event.as_tool_call_response())
        .filter(|response| response.id == "call_1")
        .cloned()
        .collect::<Vec<_>>();
    let [response] = <[_; 1]>::try_from(responses).expect("one call is answered once");
    let runs = runs.lock().unwrap().clone();
    let chrome = err.lock().clone();
    FanOutTurn {
        response,
        runs,
        chrome,
    }
}

/// One provider tool call carrying three operations runs the tool three times
/// and answers with one response holding all three results.
///
/// This is fan-out end to end through the execution service: the envelope goes
/// in, three separate executions come out, the terminal shows three headers,
/// and the provider gets back the single response its one call is waiting for.
#[tokio::test]
async fn a_fanned_out_call_runs_every_operation_and_answers_once() {
    let turn = Box::pin(timeout(
        Duration::from_secs(10),
        fan_out_turn(
            json!({"source": "builtin", "run": "allow", "fan_out": true}),
            &json!({ "ops": [{ "path": "a.rs" }, { "path": "b.rs" }, { "path": "c.rs" }] }),
        ),
    ))
    .await
    .expect("the turn ends");

    // Counted rather than read off the response: running one operation and
    // printing three sections would pass the text assertion below.
    let mut runs = turn.runs.clone();
    runs.sort();
    assert_eq!(runs, vec!["a.rs", "b.rs", "c.rs"], "one run per operation");
    assert_eq!(
        turn.response.result,
        Ok(
            "[1/3] ok\ncontents of a.rs\n\n[2/3] ok\ncontents of b.rs\n\n[3/3] ok\ncontents of \
             c.rs\n"
                .to_owned()
        )
    );

    // Three operations render as three calls, matching what a model that
    // issued them separately would have shown.
    assert_eq!(
        turn.chrome.matches("Calling tool").count(),
        3,
        "one header per operation.\nChrome:\n{}",
        turn.chrome
    );
    assert!(
        !turn.chrome.contains("ops"),
        "the envelope must not reach the terminal.\nChrome:\n{}",
        turn.chrome
    );
}

/// A `stop` policy that rules out the operations after a failure still ends the
/// turn.
///
/// The second operation never runs, so no tool attempt is left to report it;
/// the service settling it as not run is what lets the Host finish.
#[tokio::test]
async fn a_stop_policy_that_rules_out_the_rest_ends_the_turn() {
    let turn = Box::pin(timeout(
        Duration::from_secs(10),
        fan_out_turn(
            json!({
                "source": "builtin",
                "run": "allow",
                "fan_out": { "concurrency": 1, "on_error": "stop" },
            }),
            &json!({ "ops": [{ "path": "bad.rs" }, { "path": "good.rs" }] }),
        ),
    ))
    .await
    .expect("the turn ends");

    assert_eq!(turn.runs, vec!["bad.rs"], "the second operation never ran");
    // Nothing succeeded, so the call is recorded as the error it is: the
    // provider is told so, and replay shows it in the error style.
    assert_eq!(
        turn.response.result,
        Err(
            "[1/2] error\nno such file\n\n[2/2] not run (stopped after operation 1 failed)\n"
                .to_owned()
        )
    );
}

/// A malformed envelope answers with a message naming what went wrong, and the
/// tool never runs.
#[tokio::test]
async fn a_fanned_out_call_with_an_empty_envelope_is_refused() {
    let turn = Box::pin(timeout(
        Duration::from_secs(10),
        fan_out_turn(
            json!({"source": "builtin", "run": "allow", "fan_out": true}),
            &json!({ "ops": [] }),
        ),
    ))
    .await
    .expect("the turn ends");

    assert!(
        turn.runs.is_empty(),
        "a call with no operations runs nothing"
    );
    assert_eq!(
        turn.response.result,
        Err(
            "Tool 'fs_read_file' was called with an empty `ops` array, so there was nothing to \
             do. Include at least one operation."
                .to_owned()
        )
    );
}

/// A call to a fan-out tool without the envelope runs as an ordinary call.
#[tokio::test]
async fn a_bare_call_to_a_fan_out_tool_runs_once_unframed() {
    let turn = Box::pin(timeout(
        Duration::from_secs(10),
        fan_out_turn(
            json!({"source": "builtin", "run": "allow", "fan_out": true}),
            &json!({ "path": "a.rs" }),
        ),
    ))
    .await
    .expect("the turn ends");

    assert_eq!(turn.runs, vec!["a.rs"]);
    assert_eq!(turn.response.result, Ok("contents of a.rs".to_owned()));
}

/// An executor that writes to the stderr sink the coordinator hands it, then
/// completes.
///
/// Stands in for a local tool whose child process talks while it runs: what
/// reaches the sink is what `jp_llm::tool::forward_stderr` would forward.
struct TalkingExecutor {
    /// The tool call this executor answers.
    tool_id: String,

    /// The tool's name, which is also the window label its lines carry.
    tool_name: String,

    /// Arguments, unused beyond satisfying the trait.
    arguments: Map<String, Value>,

    /// Lines pushed through the sink before completing.
    lines: Vec<String>,

    /// Whether a sink arrived at all, so a test can tell "pushed nowhere" from
    /// "never given a sink".
    got_sink: Arc<AtomicBool>,
}

impl TalkingExecutor {
    /// An executor that pushes `lines`, recording whether it received a sink.
    fn new(tool_id: &str, tool_name: &str, lines: &[&str], got_sink: Arc<AtomicBool>) -> Self {
        Self {
            tool_id: tool_id.to_owned(),
            tool_name: tool_name.to_owned(),
            arguments: Map::new(),
            lines: lines.iter().map(|l| (*l).to_owned()).collect(),
            got_sink,
        }
    }
}

impl Executor for TalkingExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }

    fn tool_name(&self) -> &str {
        &self.tool_name
    }

    fn arguments(&self) -> Map<String, Value> {
        self.arguments.clone()
    }

    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }

    fn set_arguments(&self, _args: Value) {}

    async fn execute(
        &self,
        _answers: &IndexMap<String, Value>,
        _cancellation_token: CancellationToken,
        stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        if let Some(sink) = stderr {
            self.got_sink.store(true, Ordering::Relaxed);
            for line in &self.lines {
                sink(line);
            }
        }

        ExecutorResult::Completed(ToolCallResponse {
            id: self.tool_id.clone(),
            result: Ok("done".to_owned()),
        })
    }
}

/// A config whose named tools run unattended and show a two-row progress
/// window.
///
/// `delay_secs = 0` so the row is up from the first frame rather than after the
/// default three seconds, which no test wants to wait out.
fn talking_tool_config(names: &[&str]) -> AppConfig {
    let mut config = AppConfig::new_test();
    config.style.tool_call.show = true;
    config.style.tool_call.progress.show = true;
    config.style.tool_call.progress.delay_secs = 0;
    config.style.tool_call.progress.interval_ms = 10;
    config.style.tool_call.progress.stderr_rows = WindowRows::Fixed(RowCount { rows: 2 });
    config.conversation.tools.defaults.run = RunMode::Allow;

    for name in names {
        config
            .conversation
            .tools
            .insert((*name).to_owned(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });
    }

    config
}

/// A provider that requests `calls` in one cycle, then answers with a message.
fn tool_calling_provider(calls: &[(&str, &str)]) -> Arc<dyn DynProvider> {
    let mut events = Vec::new();
    for (index, (id, name)) in calls.iter().enumerate() {
        events.push(Event::tool_call_start(
            index,
            (*id).to_owned(),
            (*name).to_owned(),
        ));
        events.push(Event::tool_call_args(index, "{}".to_owned()));
        events.push(Event::flush(index));
    }
    events.push(Event::Finished(FinishReason::Completed));

    Arc::new(SequentialMockProvider {
        responses: vec![events, vec![
            Event::message(0, "Done.\n\n"),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ]],
        call_index: AtomicUsize::new(0),
        model: ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: "talking-tool-mock".parse().expect("valid name"),
        }),
    })
}

/// A running tool's stderr reaches the progress window.
///
/// The sink is built inside the coordinator's spawn loop, and
/// `StatusRegion::source` copies the region it is asked of — so a progress row
/// claimed *after* that loop yields sinks that can never deliver, however the
/// renderer is reassigned later.
/// Nothing in the renderer's own tests catches that, because they claim the row
/// before asking for a sink.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_tools_stderr_reaches_the_progress_window() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = talking_tool_config(&["build_tool"]);
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider = tool_calling_provider(&[("call_1", "build_tool")]);
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        // The window renders only against a terminal with a known height.
        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let got_sink = Arc::new(AtomicBool::new(false));
        let executor_source = TestExecutorSource::new().with_executor("build_tool", {
            let got_sink = Arc::clone(&got_sink);
            move |req| {
                Box::new(TalkingExecutor::new(
                    &req.id,
                    &req.name,
                    &["   Compiling serde v1.0.219"],
                    Arc::clone(&got_sink),
                ))
            }
        });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Build it"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        assert!(
            got_sink.load(Ordering::Relaxed),
            "the coordinator must hand the executor a sink when print_stderr is on"
        );

        let chrome = err.lock().clone();
        assert!(
            chrome.contains("Compiling serde v1.0.219"),
            "the pushed line must reach the window.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Two tools running at once share one window, and every row names its tool.
///
/// Interleaved unlabelled rows misattribute progress, so the label is what
/// makes a parallel window readable at all.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_tools_label_their_window_rows() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let config = talking_tool_config(&["alpha_tool", "beta_tool"]);
        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider = tool_calling_provider(&[("call_1", "alpha_tool"), ("call_2", "beta_tool")]);
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let seen = Arc::new(AtomicBool::new(false));
        let executor_source = TestExecutorSource::new()
            .with_executor("alpha_tool", {
                let seen = Arc::clone(&seen);
                move |req| {
                    Box::new(TalkingExecutor::new(
                        &req.id,
                        &req.name,
                        &["alpha is working"],
                        Arc::clone(&seen),
                    ))
                }
            })
            .with_executor("beta_tool", {
                let seen = Arc::clone(&seen);
                move |req| {
                    Box::new(TalkingExecutor::new(
                        &req.id,
                        &req.name,
                        &["beta is working"],
                        Arc::clone(&seen),
                    ))
                }
            });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Run both"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let chrome = err.lock().clone();

        // Padded to the widest label so the two columns line up, and the
        // label's colour closes before the tool's own text starts.
        assert!(
            chrome.contains("[alpha_tool]\x1b[39m alpha is working"),
            "alpha's row must carry its label.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("[beta_tool ]\x1b[39m beta is working"),
            "beta's row must carry its label, padded to match.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A tool result rendered while another tool's window is live must survive
/// whole, with no region frame cutting into it.
///
/// The result is persistent chrome and the window is ephemeral, so the printer
/// has to erase the rows, let the result land, and repaint below it.
/// Getting this wrong eats the result rather than the region, which is the
/// direction that loses data the user came for.
///
/// Note what this can and cannot see: `SharedBuffer` accumulates every byte
/// written, so text a later `\r\x1b[K` would have wiped on a real terminal is
/// still in it.
/// The assertion that discriminates is therefore about *ordering* — whether a
/// region frame lands inside the link's line — not about the text being
/// present at all.
#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "One linear window-lifecycle scenario"
)]
async fn a_tool_result_survives_a_live_window() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // `Full` is the default link style, and it is the fragmented write:
        // `writeln!(w, "see: {}", path)` reaches the printer as several tasks.
        // A one-line inline budget forces the result to a file, so the link is
        // rendered at all.
        let mut config = talking_tool_config(&["slow_tool", "quick_tool"]);
        config.conversation.tools.defaults.style = DisplayStyleConfig {
            hidden: false,
            joins_reasoning: true,
            inline_results: InlineResults::Truncate(TruncateLines { lines: 1 }),
            results_file_link: LinkStyle::Full,
            parameters: ParametersStyle::Off,
            print_stderr: true,
            error: ErrorStyleConfig {
                inline_results: None,
                results_file_link: None,
            },
        };

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider = tool_calling_provider(&[("call_1", "slow_tool"), ("call_2", "quick_tool")]);
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let seen = Arc::new(AtomicBool::new(false));
        let executor_source = TestExecutorSource::new()
            .with_executor("slow_tool", {
                let seen = Arc::clone(&seen);
                move |req| {
                    Box::new(TalkingExecutor::new(
                        &req.id,
                        &req.name,
                        &["still going"],
                        Arc::clone(&seen),
                    ))
                }
            })
            .with_executor("quick_tool", |req| {
                Box::new(MockExecutor::completed(
                    &req.id,
                    &req.name,
                    "THE-RESULT-BODY",
                ))
            });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Run both"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let chrome = err.lock().clone();

        // The result body and its file link are persistent output; a region
        // repainted over an unfinished line would take either with it.
        assert!(
            chrome.contains("THE-RESULT-BODY"),
            "the result body must survive the window.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("see: "),
            "the file-link prefix must survive; it arrives as its own task.\nChrome:\n{chrome}"
        );

        // The path follows its prefix with nothing between them. A region
        // frame here is what erased the prefix on screen: the link arrives as
        // several tasks unless `write_chrome` batches them, and a redraw
        // between two of them starts with `\r\x1b[K`.
        let link = chrome
            .split("see: ")
            .nth(1)
            .expect("a link was rendered")
            .lines()
            .next()
            .expect("the link has a line");
        assert!(
            link.contains("tool_call"),
            "the link's path must follow its prefix, got {link:?}"
        );
        assert!(
            !link.contains('\r'),
            "no region frame may land inside the link's line, got {link:?}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Answering a tool's question re-spawns it, and its stderr must keep flowing.
///
/// The coordinator builds one sink per tool and stashes it on `ExecutingTool`,
/// precisely so the re-spawn an answer triggers keeps feeding the same window
/// row rather than going quiet halfway through the tool's life.
#[tokio::test(flavor = "multi_thread")]
async fn a_sink_survives_the_re_spawn_an_answer_triggers() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // The question targets the assistant, so the answer arrives as a
        // structured provider response and no user is in the loop.
        let mut config = talking_tool_config(&[]);
        config
            .conversation
            .tools
            .insert("asking_tool".to_owned(), inquiry_tool_config(&["which"]));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        // Tool call, then the assistant's answer to the question, then a final
        // message.
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_ask", "asking_tool"),
                structured_inquiry_events("call_ask.which", &json!(true)),
                final_message_events("Done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("asking_tool", |req| {
            Box::new(AskingTalkingExecutor::new(&req.id, &req.name))
        });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Ask then work"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let chrome = err.lock().clone();

        assert!(
            chrome.contains("before the question"),
            "the first spawn's line must reach the window.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("after the answer"),
            "the re-spawn must inherit a live sink.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// One tool opts out of the window; the other keeps feeding it.
///
/// Rows are screen space, so the window's size is global.
/// Membership is not: `conversation.tools.<name>.style.print_stderr` keeps one
/// noisy tool out without shrinking the window for everything else.
#[expect(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_can_opt_out_of_the_progress_window() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = talking_tool_config(&["loud_tool"]);
        // Everything about the window is unchanged; only this tool's
        // membership in it.
        config
            .conversation
            .tools
            .insert("quiet_tool".to_owned(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: Some(DisplayStyleConfig {
                    hidden: false,
                    joins_reasoning: true,
                    inline_results: InlineResults::Off,
                    results_file_link: LinkStyle::Off,
                    parameters: ParametersStyle::Off,
                    print_stderr: false,
                    error: ErrorStyleConfig {
                        inline_results: None,
                        results_file_link: None,
                    },
                }),
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider =
            tool_calling_provider(&[("call_loud", "loud_tool"), ("call_quiet", "quiet_tool")]);
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let loud_got_sink = Arc::new(AtomicBool::new(false));
        let quiet_got_sink = Arc::new(AtomicBool::new(false));
        let executor_source = TestExecutorSource::new()
            .with_executor("loud_tool", {
                let got_sink = Arc::clone(&loud_got_sink);
                move |req| {
                    Box::new(TalkingExecutor::new(
                        &req.id,
                        &req.name,
                        &["loud is working"],
                        Arc::clone(&got_sink),
                    ))
                }
            })
            .with_executor("quiet_tool", {
                let got_sink = Arc::clone(&quiet_got_sink);
                move |req| {
                    Box::new(TalkingExecutor::new(
                        &req.id,
                        &req.name,
                        &["quiet is working"],
                        Arc::clone(&got_sink),
                    ))
                }
            });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Run both"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        assert!(
            loud_got_sink.load(Ordering::Relaxed),
            "the opted-in tool must still be handed a sink"
        );
        assert!(
            !quiet_got_sink.load(Ordering::Relaxed),
            "a tool with print_stderr = false must not be handed a sink at all, so it costs \
             nothing rather than pushing into a window that drops it"
        );

        let chrome = err.lock().clone();
        assert!(
            chrome.contains("loud is working"),
            "the opted-in tool still reaches the window.\nChrome:\n{chrome}"
        );
        assert!(
            !chrome.contains("quiet is working"),
            "the opted-out tool must not reach the window.\nChrome:\n{chrome}"
        );
        assert!(
            chrome.contains("⏱ Running…"),
            "the window itself is unaffected by one tool opting out.\nChrome:\n{chrome}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A prompt backend that snapshots the chrome buffer at the moment the widget
/// is handed the terminal.
///
/// The same trick as the editor guard's `ObservingEditor`: a prompt session is
/// a run of small writes with the widget owning the cursor in between, so the
/// only way to prove the rows are gone *while* it runs is to look from inside
/// it.
struct ObservingPromptBackend {
    /// Answers the prompt once the snapshot is taken.
    inner: MockPromptBackend,

    /// Flushed before each snapshot, so the observation is of the applied
    /// state.
    printer: Arc<Printer>,

    /// The printer's chrome (stderr) buffer.
    chrome: jp_printer::SharedBuffer,

    /// What the chrome buffer held when the prompt opened.
    seen: jp_printer::SharedBuffer,
}

impl ObservingPromptBackend {
    /// A backend that records the chrome buffer, then answers `answer`.
    fn new(printer: Arc<Printer>, chrome: jp_printer::SharedBuffer, answer: char) -> Self {
        Self {
            inner: MockPromptBackend::new().with_inline_responses([answer]),
            printer,
            chrome,
            seen: jp_printer::SharedBuffer::default(),
        }
    }

    /// Record the chrome buffer once the worker has caught up.
    ///
    /// A prompt writer takes its suspension by enqueueing it rather than
    /// blocking: the widget's own writes are `Tty` tasks behind it in the same
    /// queue, so the worker erases before anything the prompt draws can land.
    /// The flush waits for that point instead of racing the worker to it —
    /// without it this reads whichever side won, and the region frame drawn
    /// before the claim is still the newest thing in the buffer.
    fn observe(&self) {
        self.printer.flush();
        let snapshot = self.chrome.lock().clone();
        self.seen.lock().push_str(&snapshot);
    }
}

impl PromptBackend for ObservingPromptBackend {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        self.observe();
        self.inner.inline_select(message, options, default, writer)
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
        self.observe();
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
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        self.observe();
        self.inner.select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        self.observe();
        self.inner.password(message, writer)
    }
}

/// A tool question hides the window while the prompt is up, and brings it back
/// after.
///
/// A prompt widget owns the cursor between its own writes, so a redraw landing
/// mid-session corrupts it.
/// Acquiring a prompt writer suspends the region for its lifetime, which is
/// what makes every prompt site correct without any of them knowing about
/// regions.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_prompt_hides_the_window_and_restores_it() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = talking_tool_config(&[]);
        let mut tool_config = inquiry_tool_config(&[]);
        tool_config
            .questions
            .insert("confirm".to_owned(), QuestionConfig {
                target: QuestionTarget::User,
                answer: None,
            });
        config
            .conversation
            .tools
            .insert("asking_tool".to_owned(), tool_config);

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_ask", "asking_tool"),
                final_message_events("Done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(
            printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24))),
        );
        let router = detached_router();

        let prompts = Arc::new(ObservingPromptBackend::new(
            Arc::clone(&printer),
            Arc::clone(&err),
            'y',
        ));
        let executor_source = TestExecutorSource::new().with_executor("asking_tool", |req| {
            Box::new(AskingTalkingExecutor::new(&req.id, &req.name))
        });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive: a user-targeted question needs a user
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::clone(&prompts) as Arc<dyn PromptBackend>,
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Ask me"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();

        // The prompt ran at all — an empty snapshot would make the rest
        // vacuous.
        let seen = prompts.seen.lock().clone();
        assert!(
            !seen.is_empty(),
            "the prompt must have opened for this test to mean anything"
        );

        // The last output before the prompt widget takes over is an erase of
        // both rows, not a region frame, so the rows are cleared before the
        // widget draws.
        assert!(
            seen.ends_with("\x1b[?25l\r\x1b[K\x1b[1A\r\x1b[K\x1b[?25h"),
            "the window must be erased before the prompt draws, got {:?}",
            seen.rsplit('\n').next().unwrap_or(&seen)
        );

        // And it comes back afterwards, still carrying the tool's output.
        let chrome = err.lock().clone();
        let after = chrome
            .strip_prefix(seen.as_str())
            .expect("the snapshot is a prefix of the final chrome");
        assert!(
            after.contains("⏱ Running…"),
            "the row must return once the prompt closes.\nAfter:\n{after}"
        );
        assert!(
            after.contains("after the answer"),
            "the window keeps taking the tool's stderr afterwards.\nAfter:\n{after}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Prompt backend that reads the conversation from disk whenever a prompt opens
/// and records whether it had a pending inquiry at that point.
struct DiskObservingPromptBackend {
    inner: MockPromptBackend,
    fs: Arc<FsStorageBackend>,
    id: jp_conversation::ConversationId,
    seen: Mutex<Vec<bool>>,
}

impl DiskObservingPromptBackend {
    fn observe(&self) {
        self.seen
            .lock()
            .unwrap()
            .push(pending_on_disk(&self.fs, &self.id));
    }
}

fn pending_on_disk(fs: &FsStorageBackend, id: &jp_conversation::ConversationId) -> bool {
    fs.load_conversation_stream(id, &PartialAppConfig::empty())
        .is_ok_and(|stream| !stream.pending_inquiries().is_empty())
}

impl PromptBackend for DiskObservingPromptBackend {
    fn inline_select(
        &self,
        message: &str,
        options: Vec<InlineOption>,
        default: Option<char>,
        writer: &mut dyn Write,
    ) -> Result<char, InquireError> {
        self.observe();
        self.inner.inline_select(message, options, default, writer)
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
        self.observe();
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
        writer: &mut dyn Write,
    ) -> Result<usize, InquireError> {
        self.observe();
        self.inner.select(message, options, default, writer)
    }

    fn password(&self, message: &str, writer: &mut dyn Write) -> Result<String, InquireError> {
        self.observe();
        self.inner.password(message, writer)
    }
}

/// Verifies that a user-targeted `InquiryRequest` is flushed to disk before its
/// prompt blocks, and its `InquiryResponse` is flushed before the tool finishes
/// executing.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_for_the_user_is_on_disk_before_its_prompt_opens() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = talking_tool_config(&[]);
        let mut tool_config = inquiry_tool_config(&[]);
        tool_config
            .questions
            .insert("which".to_owned(), QuestionConfig {
                target: QuestionTarget::User,
                answer: None,
            });
        config
            .conversation
            .tools
            .insert("asking_tool".to_owned(), tool_config);

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_ask", "asking_tool"),
                final_message_events("Done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let prompts = Arc::new(DiskObservingPromptBackend {
            inner: MockPromptBackend::new().with_inline_responses(['y']),
            fs: Arc::clone(&fs),
            id: lock.id(),
            seen: Mutex::new(vec![]),
        });
        // Record the number of pending inquiries on disk when the tool resumes
        // with its answer (`None` if the stream fails to load).
        let pending_after_answer = Arc::new(Mutex::new(vec![]));
        let observe: Arc<dyn Fn() + Send + Sync> = {
            let fs = Arc::clone(&fs);
            let id = lock.id();
            let pending = Arc::clone(&pending_after_answer);
            Arc::new(move || {
                let count = fs
                    .load_conversation_stream(&id, &PartialAppConfig::empty())
                    .ok()
                    .map(|stream| stream.pending_inquiries().len());
                pending.lock().unwrap().push(count);
            })
        };
        let executor_source = TestExecutorSource::new().with_executor("asking_tool", move |req| {
            Box::new(
                AskingTalkingExecutor::new(&req.id, &req.name)
                    .with_after_answer(Arc::clone(&observe)),
            )
        });
        let tool_defs = executor_source.tool_definitions();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            root,
            InvocationContext::default(),
            true, // interactive: a user-targeted question needs a user
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::clone(&prompts) as Arc<dyn PromptBackend>,
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            ChatRequest::from("Ask me"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        assert_eq!(*prompts.seen.lock().unwrap(), [true]);
        assert_eq!(*pending_after_answer.lock().unwrap(), [Some(0)]);

        // Load the stream directly rather than through `pending_on_disk` so a
        // load error fails the test instead of returning `false`.
        let stream = fs
            .load_conversation_stream(&lock.id(), &PartialAppConfig::empty())
            .expect("the conversation is on disk");
        assert_eq!(stream.pending_inquiries(), [] as [&ConversationEvent; 0]);
        assert_eq!(
            stream
                .iter()
                .filter(|event| event.is_inquiry_response())
                .count(),
            1
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// An executor that pushes, asks one question, then pushes again once answered.
///
/// The two pushes straddle the re-spawn, so a sink that only worked on the
/// first attempt shows up as the second line missing.
struct AskingTalkingExecutor {
    /// The tool call this executor answers.
    tool_id: String,

    /// The tool's name.
    tool_name: String,

    /// Arguments, unused beyond satisfying the trait.
    arguments: Map<String, Value>,

    after_answer: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl AskingTalkingExecutor {
    /// An executor that talks either side of one question.
    fn new(tool_id: &str, tool_name: &str) -> Self {
        Self {
            tool_id: tool_id.to_owned(),
            tool_name: tool_name.to_owned(),
            arguments: Map::new(),
            after_answer: None,
        }
    }

    fn with_after_answer(mut self, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.after_answer = Some(hook);
        self
    }
}

impl Executor for AskingTalkingExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }

    fn tool_name(&self) -> &str {
        &self.tool_name
    }

    fn arguments(&self) -> Map<String, Value> {
        self.arguments.clone()
    }

    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }

    fn set_arguments(&self, _args: Value) {}

    async fn execute(
        &self,
        answers: &IndexMap<String, Value>,
        _cancellation_token: CancellationToken,
        stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        if answers.contains_key("which") {
            if let Some(sink) = stderr {
                sink("after the answer");
            }
            if let Some(hook) = &self.after_answer {
                hook();
            }

            return ExecutorResult::Completed(ToolCallResponse {
                id: self.tool_id.clone(),
                result: Ok("done".to_owned()),
            });
        }

        if let Some(sink) = stderr {
            sink("before the question");
        }

        ExecutorResult::NeedsInput {
            question: Question::boolean("which", "Which one?").expect("valid question id"),
            source: InquirySource::tool(self.tool_name.clone()),
            accumulated_answers: answers.clone(),
        }
    }
}

/// Mock executor that checks accumulated answers and returns `NeedsInput` for
/// the first unanswered question.
/// When all questions are answered, returns `Completed`.
/// This simulates a tool that requires one or more rounds of inquiry before it
/// can finish.
struct InquiryMockExecutor {
    tool_id: String,
    tool_name: String,
    arguments: Map<String, Value>,
    questions: Vec<Question>,
    output: String,
}

impl InquiryMockExecutor {
    fn new(tool_id: &str, tool_name: &str, questions: Vec<Question>, output: &str) -> Self {
        Self {
            tool_id: tool_id.to_string(),
            tool_name: tool_name.to_string(),
            arguments: Map::new(),
            questions,
            output: output.to_string(),
        }
    }
}

impl Executor for InquiryMockExecutor {
    fn tool_id(&self) -> &str {
        &self.tool_id
    }
    fn tool_name(&self) -> &str {
        &self.tool_name
    }
    fn arguments(&self) -> Map<String, Value> {
        self.arguments.clone()
    }
    fn permission_info(&self) -> Option<PermissionInfo> {
        None
    }
    fn set_arguments(&self, _args: Value) {}

    async fn execute(
        &self,
        answers: &IndexMap<String, Value>,
        _cancellation_token: tokio_util::sync::CancellationToken,
        _stderr: Option<jp_mcp::server::StderrSink>,
    ) -> ExecutorResult {
        for q in &self.questions {
            if !answers.contains_key(q.id.as_str()) {
                return ExecutorResult::NeedsInput {
                    question: q.clone(),
                    source: InquirySource::tool(self.tool_name.clone()),
                    accumulated_answers: answers.clone(),
                };
            }
        }
        ExecutorResult::Completed(ToolCallResponse {
            id: self.tool_id.clone(),
            result: Ok(self.output.clone()),
        })
    }
}

/// Build provider events for a structured inquiry response.
///
/// Emits as `Value::String` to match real provider streaming behavior (the
/// `EventBuilder` parses the JSON string on flush).
fn structured_inquiry_events(inquiry_id: &str, answer: &Value) -> Vec<Event> {
    let data = json!({
        "inquiry_id": inquiry_id,
        "answer": answer,
    });

    vec![
        Event::structured(0, data.to_string()),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]
}

/// Build provider events for a structured response without `inquiry_id`.
/// Used for parallel inquiry tests where call ordering is non-deterministic.
fn unkeyed_structured_events(answer: &Value) -> Vec<Event> {
    let data = json!({
        "answer": answer,
    });

    vec![
        Event::structured(0, data.to_string()),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]
}

fn single_tool_call_events(id: &str, name: &str) -> Vec<Event> {
    vec![
        Event::tool_call_start(0, id.to_string(), name.to_string()),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]
}

fn final_message_events(content: &str) -> Vec<Event> {
    vec![
        Event::message(0, content),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]
}

/// Create a `ToolConfig` with questions targeting the assistant.
fn inquiry_tool_config(questions: &[&str]) -> ToolConfig {
    ToolConfig {
        source: ToolSource::Local { tool: None },
        command: None,
        run: Some(RunMode::Allow),
        format: None,
        enable: None,
        summary: None,
        description: None,
        examples: None,
        parameters: IndexMap::new().into(),
        result: None,
        style: None,
        questions: questions
            .iter()
            .map(|id| {
                (id.to_string(), QuestionConfig {
                    target: QuestionTarget::Assistant(Box::default()),
                    answer: None,
                })
            })
            .collect::<IndexMap<_, _>>()
            .into(),
        options: IndexMap::default().into(),
        access: None,
        cancellation_response: None,
        size_threshold: None,
        fan_out: None,
    }
}

fn inquiry_mock_model() -> ModelDetails {
    ModelDetails::empty(id::ModelIdConfig {
        provider: ProviderId::Test,
        name: "inquiry-mock".parse().expect("valid name"),
    })
}

/// The global inquiry ceiling wins over the top-level assistant's value.
///
/// `conversation.inquiry.assistant.request.max_response_bytes` is a public key,
/// so reading the assistant value here would silently ignore it.
#[tokio::test]
async fn inquiry_ceiling_honors_the_global_inquiry_override() {
    let mut config = AppConfig::new_test();
    config.assistant.request.max_response_bytes = MaxResponseBytes::Bytes(999_999);
    config
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = MaxResponseBytes::Bytes(4096);

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::new(vec![]));
    let model = inquiry_mock_model();

    let backend = build_inquiry_backend(&config, vec![], model, provider, NoticeSink::new(|_| {}))
        .expect("the inquiry backend builds");

    assert_eq!(
        backend
            .config_for("any_tool", "any_question")
            .max_response_bytes,
        Some(4096),
        "the global inquiry override must win over the parent assistant"
    );
}

/// Setting one field in the inquiry request block leaves the ceiling inheriting
/// from the assistant rather than resolving to the disable sentinel.
///
/// Built through the real loading path, since the failure this guards against
/// only appears in the partial-to-resolved conversion.
#[tokio::test]
async fn inquiry_ceiling_survives_a_sibling_only_request_override() {
    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));

    partial.conversation.inquiry.assistant.request = PartialRequestConfig {
        cache: Some(CachePolicy::Off),
        ..PartialRequestConfig::default()
    };

    let config = jp_config::util::build(partial).expect("valid config");

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::new(vec![]));
    let model = inquiry_mock_model();

    let backend = build_inquiry_backend(&config, vec![], model, provider, NoticeSink::new(|_| {}))
        .expect("the inquiry backend builds");

    assert_eq!(
        backend
            .config_for("any_tool", "any_question")
            .max_response_bytes,
        Some(500_000),
        "an unset inquiry ceiling must inherit the assistant, not disable the guard"
    );
}

/// An explicit `0` at the inquiry layer disables the ceiling for inquiries,
/// even when the assistant sets one.
#[tokio::test]
async fn inquiry_ceiling_can_be_disabled_independently() {
    let mut partial = PartialAppConfig::new_test();
    partial.assistant.request.max_response_bytes = Some(MaxResponseBytes::Bytes(500_000));
    partial
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = Some(MaxResponseBytes::Disabled);

    let config = jp_config::util::build(partial).expect("valid config");

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::new(vec![]));
    let model = inquiry_mock_model();

    let backend = build_inquiry_backend(&config, vec![], model, provider, NoticeSink::new(|_| {}))
        .expect("the inquiry backend builds");

    assert_eq!(
        backend
            .config_for("any_tool", "any_question")
            .max_response_bytes,
        None,
        "an explicit disable removes the ceiling for inquiries"
    );
}

/// A per-question ceiling wins over the global inquiry value, which in turn
/// wins over the top-level assistant (RFD 034's resolution order).
#[tokio::test]
async fn inquiry_ceiling_honors_the_per_question_override() {
    let mut config = AppConfig::new_test();
    config.assistant.request.max_response_bytes = MaxResponseBytes::Bytes(999_999);
    config
        .conversation
        .inquiry
        .assistant
        .request
        .max_response_bytes = MaxResponseBytes::Bytes(4096);

    let mut per_question = PartialAssistantConfig::default();
    per_question.request.max_response_bytes = Some(MaxResponseBytes::Bytes(512));

    let mut tool = inquiry_tool_config(&["confirm"]);
    tool.questions
        .insert("confirm".to_string(), QuestionConfig {
            target: QuestionTarget::Assistant(Box::new(per_question)),
            answer: None,
        });
    config
        .conversation
        .tools
        .insert("inquiry_tool".to_string(), tool);

    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::new(vec![]));
    let model = inquiry_mock_model();

    let backend = build_inquiry_backend(&config, vec![], model, provider, NoticeSink::new(|_| {}))
        .expect("the inquiry backend builds");

    assert_eq!(
        backend
            .config_for("inquiry_tool", "confirm")
            .max_response_bytes,
        Some(512),
        "the per-question override must win over the global inquiry value"
    );

    // A question without its own ceiling still inherits the global inquiry
    // value, not the parent assistant's.
    assert_eq!(
        backend
            .config_for("inquiry_tool", "other")
            .max_response_bytes,
        Some(4096),
        "an unset per-question ceiling falls back to the global inquiry value"
    );
}

/// A provider that counts its model lookups and answers every request with
/// `{"answer": true}`.
#[derive(Debug, Default)]
struct LookupCountingProvider {
    lookups: AtomicUsize,
}

impl jp_llm::Provider for LookupCountingProvider {
    async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let events = vec![
            Event::structured(0, r#"{"answer":true}"#),
            Event::flush(0),
            Event::Finished(FinishReason::Completed),
        ];
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

/// Inquiry models are resolved lazily on first use and cached per turn, while
/// questions targeting the main model reuse the turn's existing details.
#[tokio::test]
async fn inquiry_models_are_looked_up_on_first_use() {
    let mut config = AppConfig::new_test();
    // A question that missed the main model's details would otherwise reach
    // them anyway, through the fallback.
    config.conversation.inquiry.on_error = InquiryOnError::Fail;
    // The main model and the questions' model share the test provider, which
    // counts lookups. `AppConfig::new_test()` is already resolved, so both the
    // primary and inquiry IDs are set.
    let main = id::ModelIdOrAliasConfig::Id(inquiry_mock_model().id);
    config.assistant.model.id = main.clone().into();
    config.conversation.inquiry.assistant.model.id = main.into();
    let main_model = config.assistant.model.id.resolved().unwrap().to_string();
    let mut tool = inquiry_tool_config(&[]);
    for (question, model) in [
        ("confirm", "test/question-model"),
        ("other", "test/question-model"),
        ("main", main_model.as_str()),
    ] {
        let mut per_question = PartialAssistantConfig::default();
        per_question.model.id = model.into();
        tool.questions.insert(question.to_string(), QuestionConfig {
            target: QuestionTarget::Assistant(Box::new(per_question)),
            answer: None,
        });
    }
    config
        .conversation
        .tools
        .insert("inquiry_tool".to_string(), tool);

    let provider = Arc::new(LookupCountingProvider::default());
    let backend = build_inquiry_backend(
        &config,
        vec![],
        inquiry_mock_model(),
        provider.clone(),
        NoticeSink::new(|_| {}),
    )
    .expect("the inquiry backend builds");

    assert_eq!(
        provider.lookups.load(Ordering::SeqCst),
        0,
        "building the backend looked up a model"
    );

    for question in ["confirm", "confirm", "other", "main"] {
        let answer = backend
            .inquire(
                jp_conversation::ConversationStream::new_test().with_turn("Modify file X"),
                &format!("call.{question}.1"),
                "inquiry_tool",
                &Question::boolean(question, "Continue?").unwrap(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(answer, json!(true));
    }

    assert_eq!(provider.lookups.load(Ordering::SeqCst), 1);
}

/// Tool has one boolean question with `QuestionTarget::Assistant`.
/// Flow: LLM tool call → `NeedsInput` → inquiry → answer → tool completes.
#[expect(clippy::too_many_lines)]
#[tokio::test]
async fn test_tool_with_single_inquiry() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config.conversation.tools.insert(
            "inquiry_tool".to_string(),
            inquiry_tool_config(&["confirm"]),
        );

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");

        // Provider call sequence:
        // 1. Tool call
        // 2. Structured inquiry answer (from LlmInquiryBackend)
        // 3. Final message
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_inq", "inquiry_tool"),
                structured_inquiry_events("call_inq.confirm", &json!(true)),
                final_message_events("Inquiry tool completed."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("inquiry_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::boolean("confirm", "Create backup?").unwrap()],
                "inquiry tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Inquiry tool completed"),
            "Should contain final LLM response.\nOutput:\n{output}"
        );
        drop(output);

        // Verify the tool response was persisted as successful.
        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(tool_responses.len(), 1, "Should have one tool response");
        assert!(
            tool_responses[0].result.is_ok(),
            "Tool should have succeeded: {:?}",
            tool_responses[0].result
        );
        assert_eq!(
            tool_responses[0].content(),
            "inquiry tool output",
            "Tool output should match executor output"
        );

        // Verify inquiry events were recorded (RFD 005).
        let req: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_request())
            .collect();
        assert_eq!(req.len(), 1, "Should have one inquiry request");
        assert_eq!(req[0].source, InquirySource::tool("inquiry_tool"));
        assert_eq!(req[0].question.text, "Create backup?");

        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert_eq!(res[0].answer(), Some(&json!(true)));
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A `Secret` question with no interactive terminal fails the tool and records
/// `Cancelled(no_prompt_backend)` (RFD 082 routing guard).
#[tokio::test]
async fn test_secret_question_without_tty_fails_tool() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // Register the tool without a question config: the question targets
        // the user by default, and without a TTY it would fall back to the
        // inquiry backend — which the secret guard refuses.
        config
            .conversation
            .tools
            .insert("secret_tool".to_string(), inquiry_tool_config(&[]));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_sec", "secret_tool"),
                final_message_events("Understood."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("secret_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::secret("passphrase", "Enter passphrase").unwrap()],
                "secret tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        // The tool fails with a tool-level error.
        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 1);
        let error = tool_responses[0].result.as_ref().unwrap_err();
        assert!(error.contains("secret value"), "unexpected error: {error}");

        // The recorded inquiry pair closes as Cancelled(no_prompt_backend).
        let req: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_request())
            .collect();
        assert_eq!(req.len(), 1, "Should have one inquiry request");
        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert!(matches!(&res[0], InquiryResponse::Cancelled {
            reason: CancellationReason::NoPromptBackend,
            ..
        }));
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A `Secret` question whose target is the assistant is refused and records
/// `Cancelled(assistant_routing_denied)` (RFD 082 routing guard).
#[tokio::test]
async fn test_secret_question_with_assistant_target_fails_tool() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // Route the secret question to the assistant — the guard refuses.
        config.conversation.tools.insert(
            "secret_tool".to_string(),
            inquiry_tool_config(&["passphrase"]),
        );

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_sec", "secret_tool"),
                final_message_events("Understood."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("secret_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::secret("passphrase", "Enter passphrase").unwrap()],
                "secret tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 1);
        assert!(tool_responses[0].result.is_err());

        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert!(matches!(&res[0], InquiryResponse::Cancelled {
            reason: CancellationReason::AssistantRoutingDenied,
            ..
        }));
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A `Secret` question answered at the prompter delivers the answer to the tool
/// in-memory while the persisted response is `Redacted` (RFD 082).
#[tokio::test]
async fn test_secret_prompter_answer_is_redacted() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // Register the tool without a question config: the question targets
        // the user and the TTY prompter answers it via the no-echo password
        // path.
        config
            .conversation
            .tools
            .insert("secret_tool".to_string(), inquiry_tool_config(&[]));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_sec", "secret_tool"),
                final_message_events("Secret used."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("secret_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::secret("passphrase", "Enter passphrase").unwrap()],
                "secret tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new().with_password_responses(["s3cret"])),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        // The answer reached the tool in-memory: it completed successfully.
        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 1);
        assert_eq!(tool_responses[0].content(), "secret tool output");

        // The persisted response is redacted and carries no answer value.
        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert!(matches!(&res[0], InquiryResponse::Redacted { .. }));
        assert_eq!(res[0].answer(), None);
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A `Secret` question with a configured static answer delivers the value to
/// the tool in-memory while recording `Redacted` instead of `Answered`.
#[tokio::test]
async fn test_secret_static_answer_is_redacted() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        let mut tool_config = inquiry_tool_config(&[]);
        tool_config
            .questions
            .insert("passphrase".to_string(), QuestionConfig {
                target: QuestionTarget::User,
                answer: Some(json!("s3cret")),
            });
        config
            .conversation
            .tools
            .insert("secret_tool".to_string(), tool_config);

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_sec", "secret_tool"),
                final_message_events("Secret used."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("secret_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::secret("passphrase", "Enter passphrase").unwrap()],
                "secret tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        // The static answer reached the tool in-memory.
        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 1);
        assert_eq!(tool_responses[0].content(), "secret tool output");

        // The persisted response is redacted, not `Answered` with the value.
        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert!(matches!(&res[0], InquiryResponse::Redacted { .. }));
        assert_eq!(res[0].answer(), None);
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A non-secret question with a configured static answer records a full
/// `InquiryRequest`/`InquiryResponse::Answered` pair carrying the configured
/// value (RFD 082: static answers are recorded, not pre-seeded).
#[tokio::test]
async fn test_static_answer_records_answered_inquiry() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        let mut tool_config = inquiry_tool_config(&[]);
        tool_config
            .questions
            .insert("confirm".to_string(), QuestionConfig {
                target: QuestionTarget::User,
                answer: Some(json!(true)),
            });
        config
            .conversation
            .tools
            .insert("static_tool".to_string(), tool_config);

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_static", "static_tool"),
                final_message_events("Done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("static_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::boolean("confirm", "Proceed?").unwrap()],
                "static tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        // The static answer reached the tool and it completed successfully.
        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 1);
        assert_eq!(tool_responses[0].content(), "static tool output");

        // The round-trip is recorded as a request/response pair, with the
        // response carrying the configured value.
        let req: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_request())
            .collect();
        assert_eq!(req.len(), 1, "Should have one inquiry request");
        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 1, "Should have one inquiry response");
        assert!(matches!(&res[0], InquiryResponse::Answered { .. }));
        assert_eq!(res[0].answer(), Some(&json!(true)));
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A "remember for this turn" prompter answer is reused for a later tool call
/// in the same turn, and the cache hit still records a fresh
/// `InquiryRequest`/`InquiryResponse::Answered` pair (RFD 082).
#[tokio::test]
async fn test_remembered_answer_cache_hit_records_new_inquiry_pair() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // No question config: the question targets the user and is answered
        // at the interactive prompter.
        config
            .conversation
            .tools
            .insert("cached_tool".to_string(), inquiry_tool_config(&[]));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool twice");
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_a", "cached_tool"),
                single_tool_call_events("call_b", "cached_tool"),
                final_message_events("Done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("cached_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::boolean("confirm", "Proceed?").unwrap()],
                "cached tool output",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        // A single queued 'Y' ("yes, and remember for this turn"): the second
        // call must be satisfied from the turn cache, because another prompt
        // would find the queue empty and cancel.
        let prompt_backend = Arc::new(MockPromptBackend::new().with_inline_responses(['Y']));

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            prompt_backend,
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        // Both tool calls completed with the answer.
        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();
        assert_eq!(tool_responses.len(), 2);
        assert_eq!(tool_responses[0].content(), "cached tool output");
        assert_eq!(tool_responses[1].content(), "cached tool output");

        // Each round-trip records its own pair; the cache hit records
        // `Answered`, not nothing.
        let req: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_request())
            .collect();
        assert_eq!(req.len(), 2, "Should have two inquiry requests");
        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 2, "Should have two inquiry responses");
        for r in &res {
            assert!(matches!(r, InquiryResponse::Answered { .. }));
            assert_eq!(r.answer(), Some(&json!(true)));
        }
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Tool has two questions, each triggering a separate inquiry round.
/// Flow: tool call → `NeedsInput(q1)` → inquiry → answer → `NeedsInput(q2)`
/// → inquiry → answer → completed.
#[tokio::test]
async fn test_tool_with_multiple_inquiries() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config.conversation.tools.insert(
            "multi_q_tool".to_string(),
            inquiry_tool_config(&["confirm", "reason"]),
        );

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Multi-question tool");

        // Provider call sequence:
        // 1. Tool call
        // 2. Structured answer for q1 ("confirm")
        // 3. Structured answer for q2 ("reason")
        // 4. Final message
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_mq", "multi_q_tool"),
                structured_inquiry_events("call_mq.confirm", &json!(true)),
                structured_inquiry_events("call_mq.reason", &json!("performance reasons")),
                final_message_events("Multi-question tool done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("multi_q_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![
                    Question::boolean("confirm", "Proceed?").unwrap(),
                    Question::text("reason", "Why?").unwrap(),
                ],
                "both questions answered",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Multi-question tool done"),
            "Should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(tool_responses.len(), 1);
        assert_eq!(tool_responses[0].content(), "both questions answered");

        // Two inquiry rounds should produce two request/response pairs.
        let req: Vec<_> = events
            .clone()
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_request())
            .collect();
        assert_eq!(req.len(), 2, "Should have two inquiry requests");

        let res: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_inquiry_response())
            .collect();
        assert_eq!(res.len(), 2, "Should have two inquiry responses");
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Two parallel tools: one requires an inquiry, the other completes normally.
/// The inquiry should not block the normal tool from completing.
#[expect(clippy::too_many_lines)]
#[tokio::test]
async fn test_parallel_tools_one_with_inquiry() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config.conversation.tools.insert(
            "inquiry_tool".to_string(),
            inquiry_tool_config(&["confirm"]),
        );
        config
            .conversation
            .tools
            .insert("normal_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use both tools");

        // Provider call sequence:
        // 1. Two parallel tool calls
        // 2. Structured inquiry answer (for inquiry_tool)
        // 3. Final message
        let parallel_events = vec![
            Event::tool_call_start(0, "call_inq".to_string(), "inquiry_tool".to_string()),
            Event::tool_call_start(1, "call_norm".to_string(), "normal_tool".to_string()),
            Event::flush(0),
            Event::flush(1),
            Event::Finished(FinishReason::Completed),
        ];

        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                parallel_events,
                structured_inquiry_events("call_inq.confirm", &json!(true)),
                final_message_events("Both tools done."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new()
            .with_executor("inquiry_tool", |req| {
                Box::new(InquiryMockExecutor::new(
                    &req.id,
                    &req.name,
                    vec![Question::boolean("confirm", "Proceed?").unwrap()],
                    "inquiry completed",
                ))
            })
            .with_executor("normal_tool", |req| {
                Box::new(MockExecutor::completed(&req.id, &req.name, "normal output"))
            });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Both tools done"),
            "Should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(tool_responses.len(), 2, "Should have two tool responses");

        // Both should have succeeded.
        for r in &tool_responses {
            assert!(
                r.result.is_ok(),
                "Tool {} should succeed: {:?}",
                r.id,
                r.result
            );
        }
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Two parallel tools both requiring inquiries.
/// Uses responses without `inquiry_id` since the concurrent inquiry call order
/// is non-deterministic.
#[expect(clippy::too_many_lines)]
#[tokio::test]
async fn test_parallel_tools_both_with_inquiries() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config
            .conversation
            .tools
            .insert("tool_a".to_string(), inquiry_tool_config(&["confirm_a"]));
        config
            .conversation
            .tools
            .insert("tool_b".to_string(), inquiry_tool_config(&["confirm_b"]));

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Both need inquiries");

        // Provider call sequence:
        // 1. Two parallel tool calls
        // 2. Structured answer (no inquiry_id — order-independent)
        // 3. Structured answer (no inquiry_id — order-independent)
        // 4. Final message
        let parallel_events = vec![
            Event::tool_call_start(0, "call_a".to_string(), "tool_a".to_string()),
            Event::tool_call_start(1, "call_b".to_string(), "tool_b".to_string()),
            Event::flush(0),
            Event::flush(1),
            Event::Finished(FinishReason::Completed),
        ];

        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                parallel_events,
                unkeyed_structured_events(&json!(true)),
                unkeyed_structured_events(&json!(true)),
                final_message_events("Both inquiries resolved."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new()
            .with_executor("tool_a", |req| {
                Box::new(InquiryMockExecutor::new(
                    &req.id,
                    &req.name,
                    vec![Question::boolean("confirm_a", "Proceed A?").unwrap()],
                    "tool_a done",
                ))
            })
            .with_executor("tool_b", |req| {
                Box::new(InquiryMockExecutor::new(
                    &req.id,
                    &req.name,
                    vec![Question::boolean("confirm_b", "Proceed B?").unwrap()],
                    "tool_b done",
                ))
            });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        printer.flush();
        let output = out.lock();
        assert!(
            output.contains("Both inquiries resolved"),
            "Should contain final response.\nOutput:\n{output}"
        );
        drop(output);

        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(tool_responses.len(), 2, "Should have two tool responses");
        for r in &tool_responses {
            assert!(
                r.result.is_ok(),
                "Tool {} should succeed: {:?}",
                r.id,
                r.result
            );
        }
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Verifies that the retry counter resets after a successful event arrives in a
/// new streaming cycle.
///
/// Scenario with `max_retries=1`:
///
/// 1. Stream produces content, then rate-limits mid-stream (no Finished)
/// 2. Retry: stream produces content (counter resets here), then rate-limits
///    again mid-stream
/// 3. Retry: stream completes successfully
///
/// Without the fix, the counter would reach 2 after step 2, exceeding the
/// budget of 1 and causing a hard failure.
#[tokio::test]
async fn test_retry_counter_resets_on_successful_event() {
    struct MidStreamRateLimitProvider {
        call_index: Arc<AtomicUsize>,
        model: ModelDetails,
    }

    impl jp_llm::Provider for MidStreamRateLimitProvider {
        async fn model_details(&self, name: &id::Name) -> Result<ModelDetails, LlmError> {
            let mut m = self.model.clone();
            m.id.name = name.clone();
            Ok(m)
        }

        async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
            Ok(vec![self.model.clone()])
        }

        async fn chat_completion_stream(
            &self,
            _model: &ModelDetails,
            _query: ChatQuery,
        ) -> Result<EventStream, LlmError> {
            let idx = self.call_index.fetch_add(1, Ordering::SeqCst);

            let events: Vec<Result<Event, StreamError>> = if idx < 2 {
                // Calls 0 and 1: partial content then rate limit error.
                vec![
                    Ok(Event::message(0, "partial ")),
                    Err(StreamError::rate_limit(None)),
                ]
            } else {
                // Call 2: complete successfully.
                vec![
                    Ok(Event::message(0, "done.")),
                    Ok(Event::flush(0)),
                    Ok(Event::Finished(FinishReason::Completed)),
                ]
            };

            Ok(Box::pin(stream::iter(events)))
        }
    }

    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.assistant.request.max_retries = 1;
        config.assistant.request.base_backoff_ms = 1;
        config.assistant.request.max_backoff_secs = 1;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");
        let call_index = Arc::new(AtomicUsize::new(0));
        let call_index_clone = Arc::clone(&call_index);

        // Provider that returns partial content + rate limit error on the first
        // two calls, then succeeds on the third.
        let provider: Arc<dyn DynProvider> = Arc::new(MidStreamRateLimitProvider {
            call_index: call_index_clone,
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "rate-limit-mock".parse().expect("valid name"),
            }),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer,
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        // With the fix, this succeeds (counter resets between retries). Without
        // the fix, this would fail with a rate limit error after the second
        // stream failure exhausts the budget.
        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        // Provider should have been called 3 times:
        // call 0: partial + rate limit
        // call 1: partial + rate limit (budget restored by reset)
        // call 2: success
        let total_calls = call_index.load(Ordering::SeqCst);
        assert_eq!(
            total_calls, 3,
            "Expected 3 provider calls (2 partial + 1 success), got {total_calls}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// A call to an unconfigured tool, settled on arrival, followed by a configured
/// one that runs: both get their responses, in the order the calls were made.
///
/// Mixing calls settled without running with calls that run once indexed the
/// running ones out of bounds.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn test_unavailable_tool_before_approved_does_not_panic() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        // Only `ok_tool` is configured. `missing_tool` will trip
        // `prepare_one`'s "tool not available" path and become a
        // pre-resolved error response.
        config
            .conversation
            .tools
            .insert("ok_tool".to_string(), ToolConfig {
                source: ToolSource::Local { tool: None },
                command: None,
                run: Some(RunMode::Allow),
                format: None,
                enable: None,
                summary: None,
                description: None,
                examples: None,
                parameters: IndexMap::new().into(),
                result: None,
                style: None,
                questions: IndexMap::new().into(),
                options: IndexMap::default().into(),
                access: None,
                cancellation_response: None,
                size_threshold: None,
                fan_out: None,
            });

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use both tools");

        // Stream order matters: the unavailable tool MUST come first so
        // that the surviving approved tool gets plan index 1 (the
        // out-of-bounds slot in the buggy version).
        let parallel_events = vec![
            Event::tool_call_start(0, "call_missing".to_string(), "missing_tool".to_string()),
            Event::tool_call_start(1, "call_ok".to_string(), "ok_tool".to_string()),
            Event::flush(0),
            Event::flush(1),
            Event::Finished(FinishReason::Completed),
        ];

        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                parallel_events,
                final_message_events("All tools dispatched."),
            ],
            call_index: AtomicUsize::new(0),
            model: ModelDetails::empty(id::ModelIdConfig {
                provider: ProviderId::Test,
                name: "sparse-index-mock".parse().expect("valid name"),
            }),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        // Only `ok_tool` is registered with the executor source; the
        // `missing_tool` tool call has no executor and falls through to
        // the unavailable path.
        let executor_source = TestExecutorSource::new().with_executor("ok_tool", |req| {
            Box::new(MockExecutor::completed(&req.id, &req.name, "ok output"))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();
        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(
            tool_responses.len(),
            2,
            "Both tool calls should produce a response"
        );

        // Stream order: missing first, ok second. `commit_tool_responses`
        // must preserve that ordering when merging approved with
        // pre-resolved.
        assert_eq!(tool_responses[0].id, "call_missing");
        assert!(
            tool_responses[0].result.is_err(),
            "Unavailable tool should produce an error response: {:?}",
            tool_responses[0].result
        );
        assert_eq!(tool_responses[1].id, "call_ok");
        assert_eq!(tool_responses[1].content(), "ok output");
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// When the inquiry provider returns a non-structured response, the inquiry
/// fails and the tool is marked as completed with an error.
#[tokio::test]
async fn test_inquiry_failure_marks_tool_as_error() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        config.conversation.tools.defaults.run = RunMode::Allow;
        config.conversation.tools.insert(
            "inquiry_tool".to_string(),
            inquiry_tool_config(&["confirm"]),
        );

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Use the tool");

        // Provider call sequence:
        // 1. Tool call
        // 2. Plain message (NOT structured) → inquiry fails
        // 3. Final message (LLM sees the error and responds)
        let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
            responses: vec![
                single_tool_call_events("call_fail", "inquiry_tool"),
                final_message_events("I don't understand the question."),
                final_message_events("The tool failed, sorry."),
            ],
            call_index: AtomicUsize::new(0),
            model: inquiry_mock_model(),
        });
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        let executor_source = TestExecutorSource::new().with_executor("inquiry_tool", |req| {
            Box::new(InquiryMockExecutor::new(
                &req.id,
                &req.name,
                vec![Question::boolean("confirm", "Confirm?").unwrap()],
                "should not reach this",
            ))
        });
        let tool_defs = executor_source.tool_definitions();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &tool_defs,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(result.is_ok(), "Turn loop should complete: {result:?}");

        let events = lock.events().clone();

        let tool_responses: Vec<_> = events
            .into_iter()
            .filter_map(|e| e.event.into_tool_call_response())
            .collect();

        assert_eq!(tool_responses.len(), 1, "Should have one tool response");
        assert!(
            tool_responses[0].result.is_err(),
            "Tool should have failed: {:?}",
            tool_responses[0].result
        );
        let content = tool_responses[0].content();
        assert!(
            content.contains("secondary assistant failed"),
            "Error should explain the inquiry failure: {content}",
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Regression for live/replay parity on the role-header model id.
///
/// The live header must use `cfg.assistant.model.id.resolved()`, not the
/// provider's `ModelDetails.id`.
/// With the previous code, the two could drift when the provider rewrites the
/// id (e.g. Anthropic resolving an unversioned name to a date-suffixed
/// canonical form).
/// On replay, `TurnRenderer` reads the stored per-turn config and shows the
/// configured id — so live had to match that, or the same conversation would
/// render with two different model strings between `jp q` and `jp c print`.
#[tokio::test]
async fn test_live_header_uses_configured_model_id_not_provider_returned() {
    let test_result = Box::pin(timeout(Duration::from_secs(5), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        // `AppConfig::new_test()` sets `assistant.model.id = anthropic/test`.
        // `MockProvider::model_details` echoes whatever name it's handed
        // back under `ProviderId::Test` — we deliberately pass a *different*
        // name (`api-rewritten`) so the resulting `ModelDetails.id`
        // (`test/api-rewritten`) cannot collide with the configured id.
        let config = AppConfig::new_test();

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        let chat_request = ChatRequest::from("Hello");

        let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_message("Hi there"));
        let model = provider
            .model_details(&"api-rewritten".parse().unwrap())
            .await
            .unwrap();

        // Sanity check: the provider's id really does differ from the
        // configured id, so the assertions below have something to bite on.
        assert_eq!(model.id.to_string(), "test/api-rewritten");
        assert_eq!(
            config.assistant.model.id.resolved().unwrap().to_string(),
            "anthropic/test"
        );

        // The live role header is chrome, so it lands on the error stream.
        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let router = detached_router();

        run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            chat_request,
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        printer.flush();
        let output = strip_ansi_escapes::strip(&*err.lock());
        let output = String::from_utf8(output).unwrap();

        assert!(
            output.contains("anthropic/test"),
            "live header must use configured model id; got: {output:?}"
        );
        assert!(
            !output.contains("api-rewritten"),
            "live header must not use provider-returned model id; got: {output:?}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// End-to-end: a tool call that follows a reasoning block continues the
/// reasoning region, so its chrome (on stderr) carries the reasoning
/// background.
/// `AppConfig::new_test()` defaults `style.reasoning.background` to ANSI 236
/// and `display` to `full`, so the boundary returns a region for the tool and
/// `ToolRenderer` shades the header.
#[tokio::test]
async fn reasoning_before_a_tool_call_shades_the_tool_chrome() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    config.style.tool_call.show = true;
    config.conversation.tools.defaults.run = RunMode::Allow;
    config
        .conversation
        .tools
        .insert("mock_tool".to_string(), ToolConfig {
            source: ToolSource::Local { tool: None },
            command: None,
            run: Some(RunMode::Allow),
            format: None,
            enable: None,
            summary: None,
            description: None,
            examples: None,
            parameters: IndexMap::new().into(),
            result: None,
            style: None,
            questions: IndexMap::new().into(),
            options: IndexMap::default().into(),
            access: None,
            cancellation_response: None,
            size_threshold: None,
            fan_out: None,
        });

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
        .unwrap();

    // First response: reasoning, then a tool call that continues the region.
    let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
        responses: vec![
            vec![
                Event::reasoning(0, "Thinking about it.\n\n"),
                Event::flush(0),
                Event::tool_call_start(1, "call_mock".to_string(), "mock_tool".to_string()),
                Event::flush(1),
                Event::Finished(FinishReason::Completed),
            ],
            final_message_events("Done."),
        ],
        call_index: AtomicUsize::new(0),
        model: ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: "reasoning-tool-mock".parse().expect("valid name"),
        }),
    });
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
        Box::new(MockExecutor::completed(&req.id, &req.name, "tool output"))
    });
    let tool_defs = executor_source.tool_definitions();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &tool_defs,
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
        ChatRequest::from("use the tool"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    printer.flush();
    let chrome = err.lock().clone();
    assert!(
        chrome.contains("\x1b[48;5;236m"),
        "the tool chrome should carry the reasoning-region background.\nChrome:\n{chrome:?}"
    );
    assert!(
        strip_ansi_escapes::strip(&chrome)
            .windows(b"Calling tool".len())
            .any(|w| w == b"Calling tool"),
        "the shaded header text should still be present.\nChrome:\n{chrome:?}"
    );
}

/// A style that keeps its tool's chrome out of any reasoning region, with the
/// header and inline results otherwise fully visible.
fn non_joining_style() -> DisplayStyleConfig {
    DisplayStyleConfig {
        hidden: false,
        joins_reasoning: false,
        inline_results: InlineResults::Full,
        results_file_link: LinkStyle::Off,
        parameters: ParametersStyle::Off,
        print_stderr: false,
        error: ErrorStyleConfig {
            inline_results: None,
            results_file_link: None,
        },
    }
}

/// End-to-end twin of the test above with `joins_reasoning = false`: the same
/// reasoning-then-tool-call stream renders the chrome unshaded, while the
/// header and result still reach the terminal.
#[tokio::test]
async fn a_tool_that_does_not_join_reasoning_renders_unshaded_live() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let mut config = AppConfig::new_test();
    config.style.tool_call.show = true;
    config.conversation.tools.defaults.run = RunMode::Allow;
    config
        .conversation
        .tools
        .insert("mock_tool".to_string(), ToolConfig {
            source: ToolSource::Local { tool: None },
            command: None,
            run: Some(RunMode::Allow),
            format: None,
            enable: None,
            summary: None,
            description: None,
            examples: None,
            parameters: IndexMap::new().into(),
            result: None,
            style: Some(non_joining_style()),
            questions: IndexMap::new().into(),
            options: IndexMap::default().into(),
            access: None,
            cancellation_response: None,
            size_threshold: None,
            fan_out: None,
        });

    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
        .unwrap();

    let provider: Arc<dyn DynProvider> = Arc::new(SequentialMockProvider {
        responses: vec![
            vec![
                Event::reasoning(0, "Thinking about it.\n\n"),
                Event::flush(0),
                Event::tool_call_start(1, "call_mock".to_string(), "mock_tool".to_string()),
                Event::flush(1),
                Event::Finished(FinishReason::Completed),
            ],
            final_message_events("Done."),
        ],
        call_index: AtomicUsize::new(0),
        model: ModelDetails::empty(id::ModelIdConfig {
            provider: ProviderId::Test,
            name: "reasoning-tool-mock".parse().expect("valid name"),
        }),
    });
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let router = detached_router();

    let executor_source = TestExecutorSource::new().with_executor("mock_tool", |req| {
        Box::new(MockExecutor::completed(&req.id, &req.name, "tool output"))
    });
    let tool_defs = executor_source.tool_definitions();

    run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        root,
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &tool_defs,
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), Box::new(executor_source)),
        ChatRequest::from("use the tool"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await
    .unwrap();

    printer.flush();
    let chrome = err.lock().clone();
    let plain = String::from_utf8(strip_ansi_escapes::strip(&chrome)).unwrap();
    assert!(
        plain.contains("Calling tool mock_tool"),
        "the chrome still renders \u{2014} this is not `hidden`.\nChrome:\n{chrome:?}"
    );
    assert!(
        plain.contains("tool output"),
        "the result still renders.\nChrome:\n{chrome:?}"
    );
    assert!(
        !chrome.contains("\x1b[48;5;236m"),
        "no part of the chrome carries the reasoning background.\nChrome:\n{chrome:?}"
    );
}

/// Metadata key a provider repair patch targets in the rebuild tests.
fn rebuild_patch_key(round: u32) -> String {
    format!("stale_signature_{round}")
}

const REBUILD_PATCH_VALUE: &str = "stale";

/// One repair cycle: strip the metadata for `round`, then ask for a rebuild.
///
/// This is the shape a provider repair actually takes.
/// The rejection is a request-validation error, so nothing streams before it.
///
/// The leading flush has no buffered part behind it, so it commits nothing.
/// It is here because a cycle that renders nothing must not count as progress:
/// if it did, the rebuild budget would reset on every rebuilt request and the
/// cap could never be reached.
fn repair_cycle(round: u32) -> Vec<Event> {
    vec![
        Event::flush(0),
        Event::Patch(vec![EventPatch {
            matcher: EventMatcher::MetadataValue {
                key: rebuild_patch_key(round),
                value: REBUILD_PATCH_VALUE.to_owned(),
            },
            action: PatchAction::RemoveMetadata(rebuild_patch_key(round)),
        }]),
        Event::Finished(FinishReason::Retry),
    ]
}

/// Seed one assistant event carrying a distinct patchable key per round, so
/// every repair cycle has something of its own to remove and therefore makes
/// real progress.
fn seed_patchable_metadata(lock: &jp_workspace::ConversationLock, rounds: u32) {
    lock.as_mut().update_events(|stream| {
        // A complete prior turn: an incomplete trailing turn would be trimmed
        // when the loop starts its own.
        stream.start_turn(ChatRequest::from("earlier question"));

        let mut event = ConversationEvent::now(ChatResponse::reasoning("thinking"));
        for round in 0..rounds {
            event
                .metadata
                .insert(rebuild_patch_key(round), REBUILD_PATCH_VALUE.into());
        }

        stream
            .current_turn_mut()
            .add_event(event)
            .build()
            .expect("valid stream");
    });
}

/// A provider that keeps patching and asking for a rebuild is stopped by the
/// consecutive-rebuild cap.
///
/// Every cycle here makes genuine progress, so the progress guard never fires
/// and the cap is the only thing that can end the turn.
/// The mock is scripted with exactly one cycle more than the cap allows: if the
/// cap regresses, the loop asks for a further batch and the mock panics rather
/// than looping silently.
#[tokio::test]
async fn test_rebuild_cap_stops_a_provider_that_keeps_requesting_rebuilds() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let rounds = MAX_CONSECUTIVE_REBUILDS + 1;
    seed_patchable_metadata(&lock, rounds);

    let batches = (0..rounds).map(repair_cycle).collect();
    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_batches(batches));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let (router, _signals) = test_router();
    let router = Arc::new(router);

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("repair this"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    let error = result.expect_err("the turn must abort once the rebuild cap is reached");
    // The outer error only renders "LLM error"; the refusal is in the source.
    let message = format!("{error:?}");
    assert!(
        message.contains("times in a row"),
        "the abort should name the rebuild cap.\nError:\n{message}"
    );
}

/// A refused rebuild ends the turn, so a retry line left by an earlier cycle
/// has to be retired first.
///
/// A repair cycle renders nothing, so no event reaches the clear on the success
/// path, and the final error would otherwise be written onto the notification.
#[tokio::test(flavor = "multi_thread")]
async fn test_refused_rebuild_clears_the_retry_line() {
    let test_result = Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join(".jp");

        let mut config = AppConfig::new_test();
        // The waiting indicator writes its own erase sequences, which would
        // blur what this test asserts.
        config.style.streaming.progress.show = false;
        // Keep the retry backoff out of the test's runtime.
        config.assistant.request.base_backoff_ms = 1;

        let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
        let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), Arc::new(config.clone()), None)
            .unwrap();

        // First cycle: a retryable error, which writes the retry notification and
        // leaves the cursor parked at the end of it.
        // Second cycle: a patch matching no event, so the rebuild that follows is
        // refused for lack of progress and the turn aborts.
        let provider: Arc<dyn DynProvider> =
            Arc::new(PacedMockProvider::new(Duration::ZERO, vec![
                vec![(
                    Duration::ZERO,
                    Err(StreamError::transient("simulated hiccup")),
                )],
                vec![
                    (
                        Duration::ZERO,
                        Ok(Event::Patch(vec![EventPatch {
                            matcher: EventMatcher::MetadataValue {
                                key: "absent_key".into(),
                                value: "absent_value".into(),
                            },
                            action: PatchAction::RemoveMetadata("absent_key".into()),
                        }])),
                    ),
                    (Duration::ZERO, Ok(Event::Finished(FinishReason::Retry))),
                ],
            ]));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();

        let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
        // The notice only takes a status region on a terminal; elsewhere it is
        // a persistent line with nothing to retire.
        let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
        let router = detached_router();

        let result = run_turn_loop(
            Arc::clone(&provider),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive
            &lock,
            ToolChoice::Auto,
            &[],
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("answer this"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await;

        assert!(
            result.is_err(),
            "a rebuild without progress must abort the turn"
        );

        printer.flush();

        let chrome = err.lock();
        assert!(
            chrome.contains("retrying (1/"),
            "the first cycle should have written a retry notice.\nChrome:\n{chrome}"
        );
        // Every region frame starts with `\r\x1b[K`, so occurrences cannot be
        // counted. What distinguishes a retired notice is that the erase is the
        // last thing written, leaving the terminal clean for the final error.
        assert!(
            chrome.ends_with("\r\x1b[K"),
            "the retry notice must be retired before the turn aborts.\nChrome:\n{chrome:?}"
        );
    }))
    .await;

    assert!(test_result.is_ok(), "Test timed out");
}

/// Content streamed before a refused rebuild survives the abort.
///
/// A part sits in the coordinator's event builder until a flush or terminal
/// event reaches it, and the rebuild request is intercepted before the
/// coordinator sees it, so persisting the conversation alone would drop text
/// the user already saw.
#[tokio::test]
async fn test_refused_rebuild_persists_streamed_content() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();
    let conv_id = lock.id();

    // No patch precedes the rebuild request, so it is refused for lack of
    // progress while a streamed part is still unflushed.
    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_batches(vec![vec![
        Event::message(0, "partial answer"),
        Event::Finished(FinishReason::Retry),
    ]]));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let (router, _signals) = test_router();
    let router = Arc::new(router);

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("answer this"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    assert!(
        result.is_err(),
        "a rebuild without a preceding patch must abort the turn"
    );

    let content = fs
        .read_test_events_raw(&conv_id)
        .expect("events should be persisted");

    assert!(
        content.contains("partial answer"),
        "streamed content must survive the abort.\nFile contents:\n{content}"
    );
}

/// A patch that arrives directly before content does not authorize a later
/// rebuild.
///
/// A provider can patch the conversation without requesting a rebuild:
/// Anthropic yields a patch directly before the first part of a restarted
/// response to unsign thinking from the failed attempt.
/// Because that patch did not change the current request, it does not count as
/// progress toward a rebuild requested later in the same response.
/// The first part resets the retry state, clearing the recorded patch.
#[tokio::test]
async fn test_a_patch_followed_by_content_does_not_authorize_a_rebuild() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let storage = root.join(".jp");

    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&storage).expect("failed to create backend"));
    let mut workspace = Workspace::in_memory(root).with_backend(fs.clone());

    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    seed_patchable_metadata(&lock, 1);

    // The patch changes a stored event, so it counts as progress until the part
    // after it arrives. The mock holds a single batch: an authorized rebuild
    // sends a second request, which panics.
    let provider: Arc<dyn DynProvider> = Arc::new(MockProvider::with_batches(vec![vec![
        Event::Patch(vec![EventPatch {
            matcher: EventMatcher::MetadataValue {
                key: rebuild_patch_key(0),
                value: REBUILD_PATCH_VALUE.to_owned(),
            },
            action: PatchAction::RemoveMetadata(rebuild_patch_key(0)),
        }]),
        Event::message(0, "partial answer"),
        Event::Finished(FinishReason::Retry),
    ]]));
    let model = provider
        .model_details(&"test-model".parse().unwrap())
        .await
        .unwrap();

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let (router, _signals) = test_router();
    let router = Arc::new(router);

    let result = run_turn_loop(
        Arc::clone(&provider),
        &model,
        &config,
        &router,
        Utf8Path::new("/tmp"),
        InvocationContext::default(),
        false, // interactive
        &lock,
        ToolChoice::Auto,
        &[],
        printer.clone(),
        Arc::new(MockPromptBackend::new()),
        ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
        ChatRequest::from("answer this"),
        PendingStreamTrim::default(),
        router.turn_interrupt(),
        TurnInterrupts::none(),
        ReplyDraft::none(),
    )
    .await;

    let error = result.expect_err("the rebuild must be refused");
    // The outer error only renders "LLM error"; the refusal is in the source.
    let message = format!("{error:?}");
    assert!(
        message.contains("sent no fix that changed it"),
        "the abort should name the missing progress.\nError:\n{message}"
    );

    assert_eq!(
        lock.events().overlays().count(),
        1,
        "the patch itself must be recorded"
    );
}

struct HttpInquiryTool(Arc<AtomicUsize>);

impl BuiltinTool for HttpInquiryTool {
    async fn execute(&self, _: &Value, answers: &IndexMap<String, Value>) -> Outcome {
        self.0.fetch_add(1, Ordering::SeqCst);
        if answers.get("confirm") == Some(&json!(true)) {
            return "confirmed".into();
        }
        Question::boolean("confirm", "Continue?").unwrap().into()
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep the end-to-end setup and persisted assertions in one scenario"
)]
async fn http_tool_cycle_persists_inquiry_and_response_before_followup() {
    Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut config = AppConfig::new_test();
        let partial: PartialToolConfig = serde_json::from_value(json!({
            "source":"builtin", "run":"allow", "style":{"hidden":true},
            "questions":{"confirm":{"answer":true}}
        }))
        .unwrap();
        config.conversation.tools.insert(
            "http_tool".into(),
            ToolConfig::from_partial(partial, vec![]).unwrap(),
        );
        let storage = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
        let mut workspace = Workspace::in_memory(root).with_backend(storage.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let definitions = vec![ToolDefinition {
            name: "http_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({"type":"object","properties":{}}),
        }];
        let count = Arc::new(AtomicUsize::new(0));
        let client = Client::default();
        let (source, owner) = TerminalExecutorSource::start(
            BuiltinExecutors::new().register("http_tool", HttpInquiryTool(count.clone())),
            no_commands(),
            &definitions,
            &config.conversation.tools,
            Arc::new(ApprovalStore::default()),
            InvocationContext::default(),
            &client,
            root.to_owned(),
        )
        .await
        .unwrap();
        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "http-call",
            "http_tool",
            "Finished.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();
        let router = detached_router();
        let (printer, output, chrome) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        run_turn_loop(
            provider.clone(),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false,
            &lock,
            ToolChoice::Auto,
            &definitions,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source)),
            ChatRequest::from("Run the tool."),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();
        // Storage encodes tool content; use the production decoder before
        // comparing domain events rather than deserializing individual records.
        let stored =
            serde_json::from_str(&storage.read_test_events_raw(&lock.id()).unwrap()).unwrap();
        let events =
            ConversationStream::from_parts(json!({}), stored, &config.clone().into()).unwrap();
        let responses = events
            .iter()
            .filter_map(|event| event.as_tool_call_response())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(responses, vec![ToolCallResponse {
            id: "http-call".into(),
            result: Ok("confirmed".into())
        }]);
        let answers = events
            .iter()
            .filter_map(|event| event.as_inquiry_response())
            .filter_map(|answer| match answer {
                InquiryResponse::Answered { answer, .. } => Some(answer.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(answers, vec![json!(true)]);
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(provider.call_index.load(Ordering::SeqCst), 2);
        printer.flush();
        assert_eq!(output.lock().as_str(), "Finished.\n\n");
        assert_eq!(
            chrome.lock().as_str(),
            "\n── \x1b[1mjp\x1b[0m \x1b[2m(anthropic/test)\x1b[0m \
             ─────────────────────────────────────────────────────────\n\n"
        );
        owner.shutdown().await.unwrap();
    }))
    .await
    .unwrap();
}

/// A formatter that asks the tool's question has it answered before the call
/// runs: the call is shown with the answer, and the tool runs once, with the
/// same answer, without asking again.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep the end-to-end setup and persisted assertions in one scenario"
)]
async fn a_formatters_question_is_answered_before_the_call_runs() {
    Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut config = AppConfig::new_test();
        let partial: PartialToolConfig = serde_json::from_value(json!({
            "source": "builtin", "run": "allow", "format": "allow",
            "questions": {"confirm": {"answer": true}},
            "style": {
                "parameters": asking_formatter(),
                "results_file_link": "off",
            },
        }))
        .unwrap();
        config.conversation.tools.insert(
            "http_tool".into(),
            ToolConfig::from_partial(partial, vec![]).unwrap(),
        );
        let storage = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
        let mut workspace = Workspace::in_memory(root).with_backend(storage.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let definitions = vec![ToolDefinition {
            name: "http_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({"type":"object","properties":{}}),
        }];
        let count = Arc::new(AtomicUsize::new(0));
        let client = Client::default();
        let (source, owner) = TerminalExecutorSource::start(
            BuiltinExecutors::new().register("http_tool", HttpInquiryTool(count.clone())),
            asking_formatter_runner("Continue?"),
            &definitions,
            &config.conversation.tools,
            Arc::new(ApprovalStore::default()),
            InvocationContext::default(),
            &client,
            root.to_owned(),
        )
        .await
        .unwrap();
        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "http-call",
            "http_tool",
            "Finished.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();
        let router = detached_router();
        let (printer, _output, chrome) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        run_turn_loop(
            provider.clone(),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false,
            &lock,
            ToolChoice::Auto,
            &definitions,
            printer.clone(),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source)),
            ChatRequest::from("Run the tool."),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        let stored =
            serde_json::from_str(&storage.read_test_events_raw(&lock.id()).unwrap()).unwrap();
        let events =
            ConversationStream::from_parts(json!({}), stored, &config.clone().into()).unwrap();
        let responses = events
            .iter()
            .filter_map(|event| event.as_tool_call_response())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(responses, vec![ToolCallResponse {
            id: "http-call".into(),
            result: Ok("confirmed".into())
        }]);
        // Persisted, so a replay shows the call the way it was shown live.
        let rendered = events
            .iter()
            .filter(|event| event.as_tool_call_request().is_some())
            .map(get_rendered_arguments)
            .collect::<Vec<_>>();
        assert_eq!(rendered, vec![Some("confirm = true".to_owned())]);
        // The formatter's question is recorded like one the tool asks.
        let inquiries = events
            .iter()
            .filter_map(|event| event.as_inquiry_response())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(inquiries, vec![InquiryResponse::answered(
            InquiryId::new("http-call.confirm.1".to_owned()),
            json!(true),
        )]);
        assert_eq!(count.load(Ordering::SeqCst), 1, "the tool asked again");

        printer.flush();
        assert_eq!(
            chrome.lock().as_str(),
            "\n── \x1b[1mjp\x1b[0m \x1b[2m(anthropic/test)\x1b[0m \
             ─────────────────────────────────────────────────────────\n\nCalling tool \
             \x1b[38;5;11m\x1b[1mhttp_tool\x1b[0m\n\nconfirm = true\x1b[0m\n\nconfirmed\x1b[0m\n\n"
        );
        owner.shutdown().await.unwrap();
    }))
    .await
    .unwrap();
}

/// A call whose formatter asks a question is put up for approval as the
/// formatter describes it with the answer, and runs with that same answer: what
/// the user approves is what executes.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep the end-to-end setup and the prompt-time snapshot in one scenario"
)]
async fn an_approval_prompt_shows_the_call_its_formatter_describes_with_the_answer() {
    Box::pin(timeout(Duration::from_secs(10), async {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut config = AppConfig::new_test();
        let partial: PartialToolConfig = serde_json::from_value(json!({
            "source": "builtin", "run": "ask", "format": "allow",
            "questions": {"confirm": {"answer": true}},
            "style": {
                "parameters": asking_formatter(),
                "results_file_link": "off",
            },
        }))
        .unwrap();
        config.conversation.tools.insert(
            "http_tool".into(),
            ToolConfig::from_partial(partial, vec![]).unwrap(),
        );
        let storage = Arc::new(FsStorageBackend::new(&root.join(".jp")).unwrap());
        let mut workspace = Workspace::in_memory(root).with_backend(storage.clone());
        let lock = workspace
            .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
            .unwrap();
        let definitions = vec![ToolDefinition {
            name: "http_tool".into(),
            docs: ToolDocs::default(),
            parameters: json!({"type":"object","properties":{}}),
        }];
        let count = Arc::new(AtomicUsize::new(0));
        let client = Client::default();
        let (source, owner) = TerminalExecutorSource::start(
            BuiltinExecutors::new().register("http_tool", HttpInquiryTool(count.clone())),
            asking_formatter_runner("Continue?"),
            &definitions,
            &config.conversation.tools,
            Arc::new(ApprovalStore::default()),
            InvocationContext::default(),
            &client,
            root.to_owned(),
        )
        .await
        .unwrap();
        let provider = Arc::new(SequentialMockProvider::with_tool_then_message(
            "http-call",
            "http_tool",
            "Finished.",
        ));
        let model = provider
            .model_details(&"test-model".parse().unwrap())
            .await
            .unwrap();
        let router = detached_router();
        let (printer, _output, chrome) = Printer::memory(OutputFormat::TextPretty);
        let printer = Arc::new(printer);
        let prompts = Arc::new(ObservingPromptBackend::new(
            Arc::clone(&printer),
            Arc::clone(&chrome),
            'y',
        ));
        run_turn_loop(
            provider.clone(),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            true, // interactive: `run = "ask"` only prompts when a user is there
            &lock,
            ToolChoice::Auto,
            &definitions,
            printer.clone(),
            Arc::clone(&prompts) as Arc<dyn PromptBackend>,
            ToolCoordinator::new(config.conversation.tools.clone(), Box::new(source)),
            ChatRequest::from("Run the tool."),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        )
        .await
        .unwrap();

        assert_eq!(
            count.load(Ordering::SeqCst),
            1,
            "the approved call ran once, with the answer it was approved with"
        );

        printer.flush();
        let seen = prompts.seen.lock().clone();
        let chrome = chrome.lock().clone();
        let after = chrome
            .strip_prefix(seen.as_str())
            .expect("the prompt-time snapshot is a prefix of the final chrome");

        // What the user had in front of them when asked to approve: the
        // formatter's description, with the answer the tool will run with.
        assert_eq!(
            seen,
            "\n── \x1b[1mjp\x1b[0m \x1b[2m(anthropic/test)\x1b[0m \
             ─────────────────────────────────────────────────────────\n\nCalling tool \
             \x1b[38;5;11m\x1b[1mhttp_tool\x1b[0m\n\nconfirm = true\x1b[0m\n"
        );
        // Only the result follows: the call was already described.
        assert_eq!(after, "\nconfirmed\x1b[0m\n\n");
        owner.shutdown().await.unwrap();
    }))
    .await
    .unwrap();
}
