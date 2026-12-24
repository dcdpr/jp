use std::{
    collections::{HashMap, VecDeque},
    env, fs, mem, panic,
    path::Path,
    sync::Arc,
};

use camino::Utf8PathBuf;
use chrono::{DateTime, TimeZone as _, Utc};
use futures::TryStreamExt as _;
use jp_config::{
    PartialAppConfig, ToPartial as _,
    assistant::tool_choice::ToolChoice,
    model::{
        id::{ModelIdConfig, Name, PartialModelIdConfig, PartialModelIdOrAliasConfig, ProviderId},
        parameters::{PartialCustomReasoningConfig, PartialReasoningConfig, ReasoningEffort},
    },
    providers::llm::LlmProviderConfig,
    util::build,
};
use jp_content::Resource;
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse, EventKind, ToolCallResponse},
    stream::ConversationEventWithConfig,
    thread::{Thread, ThreadBuilder},
};
use jp_test::{
    PrivateDirectory, fixtures_dir,
    mock::{Snap, Vcr, verify_snapshots},
    private_directories,
};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};
use url::Url;

use crate::{
    error::StreamErrorKind,
    event::{Event, FinishReason},
    event_builder::EventBuilder,
    model::ModelDetails,
    provider::{
        DynProvider,
        tests::test_support::{
            AgentObserver, ProviderTestRoute, ProviderTestSupport, TestRoute, number_ids,
            provider_test_support,
        },
    },
    query::{ChatQuery, QueryContext, Truncation},
    stream::EventStream,
};

/// Fail when a model calls a tool with arguments its schema does not declare.
///
/// A provider that drops or mangles the parameter schema on the way out still
/// produces a plausible-looking tool call: with nothing to go on, the model
/// invents argument names from the tool's name, and the snapshot records them
/// as though they were a real choice.
/// Checking each recorded call against the schema is what separates "the model
/// picked these arguments" from "the model never saw the schema".
///
/// Only checked while recording.
/// On playback the response is fixed and may predate the schema it is being
/// judged against, so the check would report on the past rather than on current
/// behavior.
/// What playback verifies instead is the request: a cassette matches on its
/// recorded body, so a change to what JP sends fails the test on its own.
pub(super) fn assert_tool_calls_match_schema(tools: &[ToolDefinition], events: &[TestEvent]) {
    for event in events {
        let TestEvent::Flushed(event) = event else {
            continue;
        };
        let EventKind::ToolCallRequest(call) = &event.kind else {
            continue;
        };

        let Some(tool) = tools.iter().find(|tool| tool.name == call.name) else {
            panic!(
                "model called `{}`, which was never declared; declared tools: {:?}",
                call.name,
                tools.iter().map(|tool| &tool.name).collect::<Vec<_>>()
            );
        };

        let declared = tool
            .parameters
            .get("properties")
            .and_then(serde_json::Value::as_object);

        for name in call.arguments.keys() {
            assert!(
                declared.is_some_and(|declared| declared.contains_key(name)),
                "model called `{}` with undeclared argument `{name}`, so the schema it was sent \
                 does not describe this tool; sent: {}",
                call.name,
                tool.parameters
            );
        }
    }
}

/// An entry in the per-request event log used for snapshot testing.
///
/// Captures the output of the streaming pipeline (flushed `ConversationEvent`s)
/// plus the finish signal.
#[derive(Debug, Clone)]
#[expect(dead_code, reason = "fields read via Debug formatting in snapshots")]
pub enum TestEvent {
    /// A flushed `ConversationEvent` produced by `EventBuilder`.
    Flushed(ConversationEvent),

    /// The stream finished with this reason.
    Finished(FinishReason),
}

/// Outcome of a chat request expected to be refused by the provider.
///
/// The mock server's address is redacted to `[base_url]` in error messages so
/// snapshots stay deterministic across runs.
#[derive(Debug, Clone)]
#[expect(dead_code, reason = "fields read via Debug formatting in snapshots")]
pub enum TestRefusal {
    /// The request failed before a stream was returned.
    Request(String),

    /// The stream ended with this error.
    Stream {
        kind: StreamErrorKind,
        message: String,
    },

    /// The provider answered the request.
    Answered,
}

#[allow(clippy::large_enum_variant)]
pub enum TestRequest {
    /// A chat completion request.
    Chat {
        model: ModelDetails,
        query: ChatQuery,
        #[expect(clippy::type_complexity)]
        assert: Arc<dyn Fn(&[Vec<TestEvent>])>,
        /// Runs after the turn completes, with the full conversation history.
        #[expect(clippy::type_complexity)]
        assert_history: Arc<dyn Fn(&[ConversationEventWithConfig])>,
    },

    /// List all models.
    Models {
        #[expect(clippy::type_complexity)]
        assert: Arc<dyn Fn(&[ModelDetails])>,
    },

    /// A model details request.
    ModelDetails {
        name: String,
        #[expect(clippy::type_complexity)]
        assert: Arc<dyn Fn(&[ModelDetails])>,
    },

    /// A chat completion request the provider is expected to refuse.
    ///
    /// Built from [`Self::Chat`] by [`Self::expect_refusal`].
    /// Snapshotted as `refusal` instead of as events.
    Refused {
        model: ModelDetails,
        query: ChatQuery,
        assert: Arc<dyn Fn(&TestRefusal)>,
    },

    /// A model details request that may fail.
    ///
    /// Snapshotted as `model_lookup`, with the error text when it fails.
    ModelLookup {
        name: String,
        #[expect(clippy::type_complexity)]
        assert: Arc<dyn Fn(&Result<ModelDetails, String>)>,
    },

    /// A tool call response, given the same ID as the last tool call request in
    /// the stream.
    ToolCallResponse {
        result: Result<String, String>,
        panic_on_missing_request: bool,
    },

    /// A result for every tool call in the stream, after which the model has to
    /// answer with a message.
    ///
    /// [`Self::ToolCallResponse`] answers the last call only, which leaves the
    /// other calls of a response unanswered.
    AnswerToolCalls { result: Result<String, String> },

    /// A generic closure that takes a list of current events in the
    /// conversation stream, and returns a new request.
    #[expect(clippy::type_complexity)]
    Func(Box<dyn FnOnce(&[ConversationEventWithConfig]) -> Option<TestRequest>>),
}

impl TestRequest {
    pub fn func(f: impl FnOnce(&[ConversationEventWithConfig]) -> Option<Self> + 'static) -> Self {
        Self::Func(Box::new(f))
    }

    pub fn chat(provider: ProviderId) -> Self {
        Self::Chat {
            model: test_model_details(provider),
            query: ChatQuery {
                thread: ThreadBuilder::new()
                    .with_events({
                        // Set on the partial and resolved once, rather than
                        // mutating a resolved config: settings that inherit
                        // from `assistant` (such as `conversation.inquiry`)
                        // are filled during resolution and would otherwise
                        // keep the pre-mutation model.
                        let mut partial = PartialAppConfig::new_test();
                        partial.assistant.model.parameters.reasoning =
                            Some(PartialReasoningConfig::Off);
                        partial.assistant.model.id =
                            PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
                                provider: Some(provider),
                                name: Some("test".parse().unwrap()),
                            });
                        let config = build(partial).expect("a valid test config");

                        ConversationStream::new(config.into())
                            .with_created_at(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap())
                    })
                    .build()
                    .unwrap(),
                tools: vec![],
                tool_choice: ToolChoice::default(),
                truncation: Truncation::default(),
            },
            assert: Arc::new(|_| {}),
            assert_history: Arc::new(|_| {}),
        }
    }

    pub fn tool_call_response(result: Result<&str, &str>, panic_on_missing_request: bool) -> Self {
        Self::ToolCallResponse {
            result: result.map(Into::into).map_err(Into::into),
            panic_on_missing_request,
        }
    }

    pub fn answer_tool_calls(result: Result<&str, &str>) -> Self {
        Self::AnswerToolCalls {
            result: result.map(Into::into).map_err(Into::into),
        }
    }

    #[expect(dead_code)]
    pub fn models() -> Self {
        Self::Models {
            assert: Arc::new(|_| {}),
        }
    }

    pub fn model(mut self, model: ModelIdConfig) -> Self {
        let Some(thread) = self.as_thread_mut() else {
            return self;
        };

        let mut delta = PartialAppConfig::empty();
        delta.assistant.model.id = PartialModelIdOrAliasConfig::Id(model.to_partial());
        thread.events.add_config_delta(delta);

        if let Self::Chat { model: m, .. } = &mut self {
            m.id = model;
        }

        self
    }

    /// Replace the model details used to build the request.
    ///
    /// [`Self::chat`] seeds one fixed set of details per provider, which
    /// bypasses `map_model` entirely.
    /// Use this to exercise a model as the provider actually describes it, such
    /// as one absent from the built-in table.
    ///
    /// Apply after [`Self::model`], which sets the id sent in the request body.
    pub fn model_details(mut self, details: ModelDetails) -> Self {
        if let Self::Chat { model, .. } = &mut self {
            *model = details;
        }

        self
    }

    pub fn enable_reasoning(self) -> Self {
        self.reasoning(Some(PartialReasoningConfig::Custom(
            PartialCustomReasoningConfig {
                effort: Some(ReasoningEffort::Low),
                exclude: Some(false),
            },
        )))
    }

    pub fn reasoning(mut self, reasoning: Option<PartialReasoningConfig>) -> Self {
        let Some(thread) = self.as_thread_mut() else {
            return self;
        };

        // Set on the base config directly. The test infra rebuilds the stream
        // via clear/extend which drops trailing ConfigDeltas (those placed
        // after the last event in the stream).
        //
        // Routed through the partial and re-resolved rather than mutated in
        // place: settings that inherit from `assistant` are filled during
        // resolution, so an in-place edit would leave them on the old value.
        let mut partial = thread.events.base_config().to_partial();
        partial.assistant.model.parameters.reasoning = reasoning;
        let base = build(partial).expect("a valid test config");

        let placeholder = ConversationStream::new(thread.events.base_config());
        let stream = std::mem::replace(&mut thread.events, placeholder);
        thread.events = stream.with_base_config(Arc::new(base));

        self
    }

    pub fn event(mut self, event: impl Into<ConversationEvent>) -> Self {
        let Some(thread) = self.as_thread_mut() else {
            return self;
        };

        thread.events.extend(std::iter::once(event.into()));
        self
    }

    pub fn chat_request(self, request: impl Into<ChatRequest>) -> Self {
        self.event(request.into())
    }

    pub fn tool_choice(mut self, choice: ToolChoice) -> Self {
        if let TestRequest::Chat { query, .. } = &mut self {
            query.tool_choice = choice;
        }

        self
    }

    pub fn tool_choice_fn(self, name: impl Into<String>) -> Self {
        self.tool_choice(ToolChoice::Function(name.into()))
    }

    /// Declare a tool with the given JSON Schema for its arguments.
    pub fn tool<S: Into<String>>(mut self, name: S, parameters: serde_json::Value) -> Self {
        if let Self::Chat { query, .. } = &mut self {
            query.tools.push(ToolDefinition {
                name: name.into(),
                docs: ToolDocs::default(),
                parameters,
            });
        }

        self
    }

    /// Declare a tool that takes no arguments.
    pub fn tool_without_parameters<S: Into<String>>(self, name: S) -> Self {
        self.tool(
            name,
            serde_json::json!({
              "type": "object",
              "properties": {}
            }),
        )
    }

    /// Add an assertion that runs after this turn, with every response so far.
    pub fn assert_chat(mut self, assert: impl Fn(&[Vec<TestEvent>]) + 'static) -> Self {
        if let Self::Chat { assert: a, .. } = &mut self {
            *a = Arc::new(assert);
        }

        self
    }

    /// Add an assertion that runs after this turn, with the full history.
    pub fn assert_history(
        mut self,
        assert: impl Fn(&[ConversationEventWithConfig]) + 'static,
    ) -> Self {
        if let Self::Chat {
            assert_history: a, ..
        } = &mut self
        {
            *a = Arc::new(assert);
        }

        self
    }

    #[expect(dead_code)]
    pub fn assert_models(mut self, assert: impl Fn(&[ModelDetails]) + 'static) -> Self {
        if let Self::Models { assert: a, .. } = &mut self {
            *a = Arc::new(assert);
        }

        self
    }

    /// Convert this [`Self::Chat`] request into [`Self::Refused`] and run
    /// `assert` on the outcome.
    ///
    /// Call this after all other [`Self::Chat`] builder methods, which are
    /// no-ops on [`Self::Refused`].
    pub fn expect_refusal(self, assert: impl Fn(&TestRefusal) + 'static) -> Self {
        match self {
            Self::Chat { model, query, .. } => Self::Refused {
                model,
                query,
                assert: Arc::new(assert),
            },
            other => other,
        }
    }

    /// Attach a resource to the chat request this request sends.
    ///
    /// Must be called after adding a chat request (see [`Self::chat_request`]);
    /// otherwise it is a no-op.
    pub fn resource(mut self, resource: Resource) -> Self {
        if let Some(thread) = self.as_thread_mut()
            && let Some(request) = thread
                .events
                .iter_mut()
                .rev()
                .find_map(ConversationEvent::as_chat_request_mut)
        {
            request.resources.push(resource);
        }

        self
    }

    pub fn as_thread(&self) -> Option<&Thread> {
        match self {
            Self::Chat { query, .. } | Self::Refused { query, .. } => Some(&query.thread),
            _ => None,
        }
    }

    pub fn as_thread_mut(&mut self) -> Option<&mut Thread> {
        match self {
            Self::Chat { query, .. } | Self::Refused { query, .. } => Some(&mut query.thread),
            _ => None,
        }
    }

    pub fn as_model_details_mut(&mut self) -> Option<&mut ModelDetails> {
        match self {
            Self::Chat { model, .. } => Some(model),
            _ => None,
        }
    }
}

impl std::fmt::Debug for TestRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Chat { model, query, .. } => f
                .debug_struct("Chat")
                .field("model", model)
                .field("query", query)
                .finish(),
            Self::Refused { model, query, .. } => f
                .debug_struct("Refused")
                .field("model", model)
                .field("query", query)
                .finish(),
            Self::Models { .. } => f.debug_struct("Models").finish(),
            Self::ModelDetails { .. } => f.debug_struct("ModelDetails").finish(),
            Self::ModelLookup { name, .. } => {
                f.debug_struct("ModelLookup").field("name", name).finish()
            }
            Self::ToolCallResponse {
                result,
                panic_on_missing_request,
            } => f
                .debug_struct("ToolCallResponse")
                .field("panic_on_missing_request", &panic_on_missing_request)
                .field("result", &result)
                .finish(),
            Self::AnswerToolCalls { result } => f
                .debug_struct("AnswerToolCalls")
                .field("result", &result)
                .finish(),
            Self::Func(_) => f.debug_struct("Fn").finish(),
        }
    }
}

/// Where one provider's fixtures for one billing route live.
///
/// Derived, so the recorder and the readers cannot disagree.
pub(crate) fn fixture_dir(provider: ProviderId, mode: ProviderTestMode) -> String {
    match mode {
        ProviderTestMode::Api => provider.to_string(),
        ProviderTestMode::Subscription => format!("{provider}_subscription"),
    }
}

/// Which billing route a recorded provider test exercises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderTestMode {
    /// The provider's API route, authenticated through its default mechanism.
    Api,

    /// The provider's subscription endpoint, authenticated with a subscription
    /// access token.
    Subscription,
}

pub async fn run_test(
    provider: ProviderId,
    test_name: impl AsRef<str>,
    requests: impl IntoIterator<Item = TestRequest>,
) -> jp_test::Result {
    run_test_mode(provider, test_name, requests, ProviderTestMode::Api).await
}

/// Run a recorded provider test through one billing route.
pub async fn run_test_mode(
    provider: ProviderId,
    test_name: impl AsRef<str>,
    requests: impl IntoIterator<Item = TestRequest>,
    mode: ProviderTestMode,
) -> jp_test::Result {
    run_chat_completion_mode(
        test_name,
        provider,
        LlmProviderConfig::default(),
        requests.into_iter().collect(),
        mode,
    )
    .await
}

pub async fn run_chat_completion(
    test_name: impl AsRef<str>,
    provider_id: ProviderId,
    config: LlmProviderConfig,
    requests: Vec<TestRequest>,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    run_chat_completion_mode(
        test_name,
        provider_id,
        config,
        requests,
        ProviderTestMode::Api,
    )
    .await
}

/// Return the environment variable that overrides the recording URL for
/// `provider` and `mode`.
///
/// Formatted as `JP_TEST_UPSTREAM_<ROUTE>` using the route's uppercase fixture
/// directory name (e.g. `JP_TEST_UPSTREAM_VLLM` or
/// `JP_TEST_UPSTREAM_OPENAI_SUBSCRIPTION`).
/// Ignored during playback.
pub(super) fn upstream_env(provider: ProviderId, mode: ProviderTestMode) -> String {
    format!(
        "JP_TEST_UPSTREAM_{}",
        fixture_dir(provider, mode).to_uppercase()
    )
}

/// Return the upstream base URL the VCR recorder forwards requests to.
///
/// Defaults to the route's configured base URL unless overridden by its
/// [`upstream_env`] variable (for example, to record a self-hosted provider
/// against a remote server instead of `localhost`).
/// Requests still pass through the local mock server so the cassette is
/// recorded.
fn record_upstream(
    provider: ProviderId,
    mode: ProviderTestMode,
    route: &dyn ProviderTestRoute,
    config: &LlmProviderConfig,
) -> String {
    env::var(upstream_env(provider, mode)).unwrap_or_else(|_| route.base_url(config))
}

/// Run a recorded provider test through one billing route.
///
/// An HTTP route records by proxying its requests through a [`Vcr`].
/// An agent route records its own traffic, and its requests go through
/// `start_query` with an MCP endpoint the agent executes tool calls against.
pub async fn run_chat_completion_mode(
    test_name: impl AsRef<str>,
    provider_id: ProviderId,
    mut config: LlmProviderConfig,
    requests: Vec<TestRequest>,
    mode: ProviderTestMode,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let test_name = test_name.as_ref();
    let support = provider_test_support(provider_id);

    // A provider billed one way has no second route to record, so its
    // subscription suite is skipped rather than failed.
    let route = match mode {
        ProviderTestMode::Api => TestRoute::Http(support.api()),
        ProviderTestMode::Subscription => match support.subscription() {
            Some(route) => route,
            None => return Ok(()),
        },
    };

    // A second billing route reaches its own model catalog, so its fixtures
    // record against the model that route serves.
    let route_model = (mode == ProviderTestMode::Subscription).then(|| route.model());
    let fixtures = fixture_dir(provider_id, mode);

    let route = match route {
        TestRoute::Http(route) => route,
        TestRoute::Agent(route) => {
            let recording = env::var("RECORD").is_ok();
            let fixtures = fixtures_dir().join(&fixtures);
            let agent = route
                .provider(&config, &fixtures.join(test_name), recording)
                .unwrap_or_else(|error| panic!("{error}"));
            let outputs = Session {
                provider: agent.provider.as_ref(),
                provider_id,
                support,
                route_model,
                agent: Some(agent.observer.as_ref()),
                recording,
                redact: &|text: String| text,
            }
            .run(requests)
            .await;
            verify_snapshots(&fixtures, test_name, outputs);

            if recording {
                assert_no_private_paths(&fixtures, test_name);
            }

            return Ok(());
        }
    };

    let vcr =
        Vcr::new(record_upstream(provider_id, mode, route, &config)).with_fixture_suffix(&fixtures);

    let recording = env::var("RECORD").is_ok();
    vcr.cassette(
        test_name,
        |rule| {
            rule.filter(|when| {
                when.any_request();
            });
        },
        |recording, url| async move {
            route.set_base_url(&mut config, url.clone());

            if !recording {
                route.use_replay_credentials(&mut config);
            }

            let provider = route
                .provider(&config, recording)
                .unwrap_or_else(|error| panic!("{error}"));
            let redact = |text: String| text.replace(&url, "[base_url]");

            Session {
                provider: provider.as_ref(),
                provider_id,
                support,
                route_model,
                agent: None,
                recording,
                redact: &redact,
            }
            .run(requests)
            .await
        },
    )
    .await?;

    if recording {
        assert_no_private_paths(&fixtures_dir().join(&fixtures), test_name);
    }

    Ok(())
}

/// The provider one recorded test runs against, and how its route behaves.
struct Session<'a> {
    provider: &'a dyn DynProvider,
    provider_id: ProviderId,
    support: &'static dyn ProviderTestSupport,

    /// Override model used by subscription routes in place of the model named
    /// on each chat request.
    route_model: Option<ModelDetails>,

    /// Observer for agent routes where the agent executes tool calls itself
    /// through the query's MCP endpoint.
    agent: Option<&'a dyn AgentObserver>,

    recording: bool,

    /// Redacts run-specific values (such as the recorder's address) from error
    /// messages.
    redact: &'a dyn Fn(String) -> String,
}

/// Tool result and assertions consumed by an agent route from the follow-up
/// [`TestRequest`].
///
/// Because an agent completes the entire tool loop within a single request, the
/// follow-up request that answers tool calls on HTTP routes is folded into the
/// same turn: the stub tool host returns `result`, and the follow-up's
/// expectations are checked against that turn's events.
struct ToolResult {
    result: Result<String, String>,

    /// Whether the turn must call a tool.
    expect_call: bool,

    /// Whether the turn must end with a message from the model.
    expect_answer: bool,
}

impl ToolResult {
    /// Verify the turn's events against `expect_call` and `expect_answer`.
    fn check(&self, responses: &[Vec<TestEvent>]) {
        if self.expect_call {
            let response = responses.last().map_or(&[][..], Vec::as_slice);
            assert!(
                response.iter().any(|event| matches!(
                    event,
                    TestEvent::Flushed(event) if event.as_tool_call_request().is_some()
                )),
                "expected the agent to call a tool, got: {response:#?}"
            );
        }

        if self.expect_answer {
            assert_answered(responses);
        }
    }

    /// Take the request at the front of `requests` when it answers tool calls.
    fn take(requests: &mut VecDeque<TestRequest>) -> Option<Self> {
        let tool_result = match requests.front()? {
            TestRequest::ToolCallResponse {
                result,
                panic_on_missing_request,
            } => Self {
                result: result.clone(),
                expect_call: *panic_on_missing_request,
                expect_answer: false,
            },
            TestRequest::AnswerToolCalls { result } => Self {
                result: result.clone(),
                expect_call: false,
                expect_answer: true,
            },
            _ => return None,
        };

        requests.pop_front();
        Some(tool_result)
    }
}

/// Default error returned by the stub tool host when a test declares no tool
/// result.
const NO_TOOL_RESULT: &str = "this test declares no result for its tool calls";

fn tool_result(follow_up: Option<&ToolResult>) -> Result<String, String> {
    follow_up.map_or_else(
        || Err(NO_TOOL_RESULT.to_owned()),
        |follow_up| follow_up.result.clone(),
    )
}

/// Fail if any fixture recorded for `test_name` contains a directory private to
/// the recording user.
///
/// See [`private_directories`] for the checked directories.
pub(crate) fn assert_no_private_paths(fixtures: &Path, test_name: &str) {
    assert_excludes_directories(fixtures, test_name, &private_directories());
}

/// Fail if any fixture recorded for `test_name` contains any directory in
/// `private`.
pub(super) fn assert_excludes_directories(
    fixtures: &Path,
    test_name: &str,
    private: &[PrivateDirectory],
) {
    let prefix = format!("{test_name}.");
    let prefix_snapshot = format!("{test_name}__");
    for entry in fs::read_dir(fixtures)
        .expect("the fixture directory")
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) && !name.starts_with(&prefix_snapshot) {
            continue;
        }

        let contents = fs::read_to_string(entry.path()).unwrap_or_default();
        for directory in private {
            if let Some(form) = directory
                .forms()
                .into_iter()
                .find(|form| contents.contains(form))
            {
                panic!(
                    "{name} names {}, a directory private to the recording user (written as \
                     `{form}`)",
                    directory.path
                );
            }
        }
    }
}

/// The working directory an agent route's requests run in: an empty directory
/// outside any repository, at the same path on every machine.
///
/// Claude Code describes its working directory to the model, git status
/// included, and the model repeats it.
/// A recording made from the checkout, or from a per-user temporary directory,
/// would carry the recording machine's paths into committed fixtures, split
/// across streamed chunks where no redaction can find it.
///
/// On Windows the temporary directory is inside the user's profile, so the
/// shared `C:\Users\Public` is used instead.
///
/// # Panics
///
/// Panics when the directory cannot be created.
pub(crate) fn agent_root() -> Utf8PathBuf {
    let base = if cfg!(windows) {
        Utf8PathBuf::from(env::var("PUBLIC").unwrap_or_else(|_| r"C:\Users\Public".to_owned()))
    } else {
        Utf8PathBuf::from("/tmp")
    };
    let root = base.join("jp-agent-recording");
    fs::create_dir_all(&root).expect("an agent recording directory");
    root
}

/// The timestamp every recorded event carries, so snapshots are deterministic.
fn timestamp() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()
}

impl Session<'_> {
    /// Send one chat request.
    ///
    /// On an agent route, invokes `start_query` with a stub MCP endpoint
    /// returning `follow_up`'s tool result.
    async fn start(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
        follow_up: Option<&ToolResult>,
    ) -> crate::error::Result<EventStream> {
        if self.agent.is_none() {
            return self.provider.chat_completion_stream(model, query).await;
        }

        // A replay never reaches the endpoint: the recording holds the
        // agent's side of every call, results included.
        let endpoint = if self.recording && !query.tools.is_empty() {
            let result = tool_result(follow_up);
            start_tool_host(&query.tools, Arc::new(move |_| result.clone())).await
        } else {
            UNREACHABLE_TOOL_HOST.parse().expect("a valid URL")
        };
        let context = QueryContext {
            root: agent_root(),
            mcp_endpoint: Some(endpoint),
            invocation: None,
        };

        Ok(self
            .provider
            .start_query(model, query, context)
            .await?
            .events)
    }

    async fn run(&self, requests: Vec<TestRequest>) -> Vec<(&'static str, Snap)> {
        let sent = Sent::of(&requests);
        let mut transcript = Transcript::default();

        let mut requests = VecDeque::from(requests);
        while let Some(request) = requests.pop_front() {
            let index = transcript.all_events.len();
            transcript.all_events.push(vec![]);
            transcript.raw_events.push(vec![]);

            // A request that resolves to nothing was declined by the test.
            let Some((request, config)) = self.prepare(request, &mut transcript) else {
                continue;
            };
            self.send(request, config, index, &mut requests, &mut transcript)
                .await;
        }

        let mut outputs = transcript.into_snapshots(sent);

        // The history an agent resumes from never crosses its protocol, so
        // nothing else records what JP handed it.
        if let Some(observer) = self.agent
            && sent.chat
        {
            outputs.push(("prepared_requests", Snap::json(observer.take_prepared())));
        }

        outputs
    }

    /// Resolve `request` against the accumulated history and populate its
    /// thread with that history plus its own events.
    ///
    /// Returns the resolved request and its base configuration, or `None` if
    /// the request's generator declined to emit one.
    fn prepare(
        &self,
        request: TestRequest,
        transcript: &mut Transcript,
    ) -> Option<(TestRequest, Arc<PartialAppConfig>)> {
        let mut request = resolve(request, self.provider_id, &transcript.history)?;

        // Only apply the route's default model when the request has not overridden it.
        if let Some(model) = &self.route_model
            && let TestRequest::Chat {
                model: requested, ..
            } = &request
            && requested.id == test_model_details(self.provider_id).id
        {
            request = request.model(model.id.clone()).model_details(model.clone());
        }

        if let TestRequest::Chat { model, query, .. } = &request {
            self.support
                .assert_rewrite_preserves_meaning(model, query.clone());
        }

        let config = Arc::new(
            request
                .as_thread()
                .map_or_else(PartialAppConfig::empty, |thread| {
                    thread.events.config().unwrap().to_partial()
                }),
        );

        if let Some(thread) = request.as_thread() {
            transcript
                .history
                .extend(thread.events.clone().into_iter().map(|mut entry| {
                    entry.event.timestamp = timestamp();
                    entry
                }));
        }

        if let Some(thread) = request.as_thread_mut() {
            thread.events.clear();
            thread.events.extend(transcript.history.clone());
            transcript.conversation_stream = Some(thread.events.clone());
        }

        Some((request, config))
    }

    /// Send a resolved request and record its output at `index`.
    ///
    /// On an agent route, a chat request also consumes the next item in
    /// `requests` if it is a tool-result follow-up.
    async fn send(
        &self,
        request: TestRequest,
        config: Arc<PartialAppConfig>,
        index: usize,
        requests: &mut VecDeque<TestRequest>,
        transcript: &mut Transcript,
    ) {
        match request {
            TestRequest::Chat {
                model,
                query,
                assert,
                assert_history,
            } => {
                let follow_up = if self.agent.is_some() {
                    ToolResult::take(requests)
                } else {
                    None
                };
                self.chat(&model, query, follow_up.as_ref(), config, index, transcript)
                    .await;

                assert(&transcript.all_events);
                assert_history(&transcript.history);
                if let Some(follow_up) = &follow_up {
                    follow_up.check(&transcript.all_events);
                }
            }
            TestRequest::Models { assert } => {
                transcript
                    .models
                    .extend(self.provider.models().await.unwrap());
                assert(&transcript.models);
            }
            TestRequest::ModelDetails { name, assert } => {
                let name: Name = name.parse().unwrap();
                let details = self.provider.model_details(&name).await.unwrap();
                transcript.model_details.push(details);
                assert(&transcript.model_details);
            }
            TestRequest::Refused {
                model,
                query,
                assert,
            } => {
                let refusal = self.refusal(&model, query).await;
                assert(&refusal);
                transcript.refusals.push(refusal);
            }
            TestRequest::ModelLookup { name, assert } => {
                let name: Name = name.parse().unwrap();
                let result = self
                    .provider
                    .model_details(&name)
                    .await
                    .map_err(|error| (self.redact)(error.to_string()));
                assert(&result);
                transcript.model_lookups.push(result);
            }
            TestRequest::ToolCallResponse { .. }
            | TestRequest::AnswerToolCalls { .. }
            | TestRequest::Func(_) => {
                unreachable!("resolved before sending")
            }
        }
    }

    /// Send one chat request and record its events as request `index`.
    async fn chat(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
        follow_up: Option<&ToolResult>,
        config: Arc<PartialAppConfig>,
        index: usize,
        transcript: &mut Transcript,
    ) {
        let tools = query.tools.clone();
        let events: Vec<Event> = self
            .start(model, query, follow_up)
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();

        // Capture the raw provider event stream before it's consumed by
        // EventBuilder. This makes provider-level misbehavior (duplicate
        // flushes, mis-ordered events) visible in snapshots: the recorded
        // events only show what `handle_flush` produced, and therefore filter
        // out idempotent duplicates.
        transcript.raw_events[index] = events.clone();

        let mut recorder = Recorder {
            history: &mut transcript.history,
            stream: transcript
                .conversation_stream
                .as_mut()
                .expect("Chat request always sets conversation_stream"),
            config,
            agent: self.agent.map(|observer| AgentResults {
                declared: tool_result(follow_up),
                received: observer
                    .tool_results()
                    .unwrap_or_else(|error| panic!("{error}")),
            }),
            executed: vec![],
        };
        let recorded = recorder.record(events);

        // A turn that decodes no events satisfies every per-event assertion
        // vacuously, so it would pass whatever the provider sent. A provider
        // answering a chat request owes at least one event.
        assert!(
            !recorded.is_empty(),
            "request {index} produced no events; the provider answered with nothing this build \
             could decode"
        );

        if self.recording {
            assert_tool_calls_match_schema(&tools, &recorded);
        }
        transcript.all_events[index] = recorded;
    }

    /// Send a chat request the provider is expected to refuse, and report how
    /// it ended.
    async fn refusal(&self, model: &ModelDetails, query: ChatQuery) -> TestRefusal {
        let stream = match self.start(model, query, None).await {
            Ok(stream) => stream,
            Err(error) => return TestRefusal::Request((self.redact)(error.to_string())),
        };

        match stream.try_collect::<Vec<_>>().await {
            Ok(_) => TestRefusal::Answered,
            Err(error) => TestRefusal::Stream {
                kind: error.kind,
                message: (self.redact)(error.message().to_owned()),
            },
        }
    }
}

/// Tracks which request kinds a test sent to determine which snapshots to
/// write.
#[derive(Debug, Clone, Copy)]
struct Sent {
    chat: bool,
    model_details: bool,
    models: bool,
}

impl Sent {
    fn of(requests: &[TestRequest]) -> Self {
        let any = |kind: fn(&TestRequest) -> bool| requests.iter().any(kind);

        Self {
            chat: any(|request| matches!(request, TestRequest::Chat { .. })),
            model_details: any(|request| matches!(request, TestRequest::ModelDetails { .. })),
            models: any(|request| matches!(request, TestRequest::Models { .. })),
        }
    }
}

/// Accumulated outputs from a recorded test run, used to produce snapshots.
#[derive(Default)]
struct Transcript {
    /// Conversation stream from the last chat request, including its response
    /// events.
    conversation_stream: Option<ConversationStream>,

    /// Each request's events, as the conversation recorded them.
    all_events: Vec<Vec<TestEvent>>,

    /// Each request's events, as the provider streamed them.
    raw_events: Vec<Vec<Event>>,

    history: Vec<ConversationEventWithConfig>,
    model_details: Vec<ModelDetails>,
    models: Vec<ModelDetails>,
    refusals: Vec<TestRefusal>,
    model_lookups: Vec<Result<ModelDetails, String>>,
}

impl Transcript {
    /// The snapshots for the kinds of request the test sent.
    fn into_snapshots(self, sent: Sent) -> Vec<(&'static str, Snap)> {
        let mut outputs = vec![];
        if sent.chat {
            outputs.extend([
                ("", Snap::debug(self.all_events)),
                ("raw_events", Snap::debug(self.raw_events)),
                (
                    "conversation_stream",
                    conversation_snapshot(self.conversation_stream.as_ref()),
                ),
            ]);
        }

        if sent.model_details {
            outputs.push(("model_details", Snap::debug(self.model_details)));
        }

        if sent.models {
            outputs.push(("models", Snap::debug(self.models)));
        }

        if !self.refusals.is_empty() {
            outputs.push(("refusal", Snap::debug(self.refusals)));
        }

        if !self.model_lookups.is_empty() {
            outputs.push(("model_lookup", Snap::debug(self.model_lookups)));
        }

        outputs
    }
}

/// The conversation as stored, without the entry IDs the host assigned.
///
/// `ConversationStream` doesn't implement `Serialize` directly, so it is
/// decomposed via `to_parts`.
fn conversation_snapshot(stream: Option<&ConversationStream>) -> Snap {
    Snap::json(stream.map(|stream| {
        let (config, mut events) = stream.to_parts().unwrap();

        // An entry ID is host-assigned randomness rather than anything the
        // provider returned, so it is dropped instead of recorded: a
        // placeholder would add a line per entry that only ever reads
        // `[event_id]`.
        //
        // What the snapshot would have checked is asserted here instead, which
        // is stricter than a placeholder: the redaction that produced one could
        // not tell a missing key from a present one.
        for event in &mut events {
            let event = event.as_object_mut().expect("stored entry is an object");
            let event_id = event.shift_remove("event_id");
            assert!(
                event_id
                    .as_ref()
                    .and_then(|id| id.as_str())
                    .is_some_and(|id| !id.is_empty()),
                "every stored entry carries a non-empty `event_id`, got {event_id:?}"
            );
        }

        serde_json::json!({ "base_config": config, "events": events })
    }))
}

/// Turn a request that depends on the history so far into the request to send.
///
/// Returns `None` for a request the test declines to send.
fn resolve(
    request: TestRequest,
    provider_id: ProviderId,
    history: &[ConversationEventWithConfig],
) -> Option<TestRequest> {
    let mut request = match request {
        TestRequest::ToolCallResponse {
            result,
            panic_on_missing_request,
        } => {
            let Some(tool_call) = history.last().and_then(|last| last.as_tool_call_request())
            else {
                assert!(
                    !panic_on_missing_request,
                    "`ToolCallResponse` must be preceded by a `ToolCallRequest`: {history:#?}"
                );
                return None;
            };

            TestRequest::chat(provider_id).event(ToolCallResponse {
                id: tool_call.id.clone(),
                result,
            })
        }
        TestRequest::AnswerToolCalls { result } => history
            .iter()
            .filter_map(|entry| entry.event.as_tool_call_request())
            .fold(TestRequest::chat(provider_id), |request, call| {
                request.event(ToolCallResponse {
                    id: call.id.clone(),
                    result: result.clone(),
                })
            })
            .assert_chat(assert_answered),
        request => request,
    };

    while let TestRequest::Func(func) = request {
        request = func(history)?;
    }

    Some(request)
}

/// Assert that the last response ends with the model's answer.
///
/// Read from the response events rather than the history, so a failure shows
/// everything the provider returned, including the finish reason.
fn assert_answered(responses: &[Vec<TestEvent>]) {
    let response = responses.last().map_or(&[][..], Vec::as_slice);
    let answer = response
        .iter()
        .rev()
        .find_map(|event| match event {
            TestEvent::Flushed(event) => Some(event),
            TestEvent::Finished(_) => None,
        })
        .and_then(|event| event.as_chat_response());

    assert!(
        matches!(answer, Some(ChatResponse::Message { message }) if !message.trim().is_empty()),
        "expected the model to answer once every tool call had a result, got: {response:#?}"
    );
}

/// Declared and observed tool results for an agent route.
struct AgentResults {
    /// Tool result declared by the test for every call.
    declared: Result<String, String>,

    /// Tool results received by the agent, keyed by tool call ID.
    received: HashMap<String, Result<String, String>>,
}

/// Records events from a single chat request into the test's history.
struct Recorder<'a> {
    history: &'a mut Vec<ConversationEventWithConfig>,
    stream: &'a mut ConversationStream,
    config: Arc<PartialAppConfig>,

    /// Tool results for an agent route, or `None` for HTTP routes.
    agent: Option<AgentResults>,

    /// Tool call IDs executed by the agent whose results have not yet been
    /// recorded.
    executed: Vec<String>,
}

impl Recorder<'_> {
    /// Build conversation events from what the provider streamed, adding each
    /// to the history.
    ///
    /// Returns them in order, ending with the reason the stream finished.
    fn record(&mut self, events: Vec<Event>) -> Vec<TestEvent> {
        let mut builder = EventBuilder::new();
        let mut recorded = vec![];

        for event in events {
            match event {
                Event::Part {
                    index,
                    part,
                    metadata,
                } => builder.handle_part(index, part, metadata),
                Event::Flush { index, metadata } => {
                    let flushed = builder
                        .handle_flush(index, metadata)
                        .expect("tool call arguments are a JSON object");
                    recorded.extend(flushed.map(|event| self.flushed(event)));
                }
                Event::Finished(reason) => {
                    recorded.extend(builder.drain().into_iter().map(|event| self.flushed(event)));
                    recorded.push(TestEvent::Finished(reason));
                }
                Event::Patch(_)
                | Event::KeepAlive
                | Event::ResponseStart
                | Event::ToolCallPending { .. }
                | Event::ToolCallPendingEnd { .. }
                | Event::Notice(_) => {}
            }
        }

        self.settle();
        recorded
    }

    /// Add one built event to the history, as the snapshot records it.
    fn flushed(&mut self, mut event: ConversationEvent) -> TestEvent {
        event.timestamp = timestamp();
        self.commit(event.clone());
        TestEvent::Flushed(event)
    }

    /// Append `event` to the history, flushing any pending agent tool results
    /// first when `event` is not a tool call.
    ///
    /// Parallel tool calls from a single response stay grouped before their
    /// results, matching HTTP routes.
    fn commit(&mut self, event: ConversationEvent) {
        let call = event.as_tool_call_request().map(|call| call.id.clone());
        match call {
            Some(id) if self.agent.is_some() => self.executed.push(id),
            _ => self.settle(),
        }

        self.push(event);
    }

    /// Record the observed tool result for each pending agent tool call.
    ///
    /// # Panics
    ///
    /// Panics if a tool call has no observed result or if the observed result
    /// differs from the result declared by the test.
    fn settle(&mut self) {
        let Some(agent) = &self.agent else {
            return;
        };

        let mut results = vec![];
        for id in mem::take(&mut self.executed) {
            let received = agent.received.get(&id).unwrap_or_else(|| {
                panic!("the agent called `{id}`, but no tool result for it reached the agent")
            });
            assert_eq!(
                received, &agent.declared,
                "agent tool call `{id}` received a different result than the test declared"
            );
            results.push(ToolCallResponse {
                id,
                result: received.clone(),
            });
        }

        for result in results {
            self.push(ConversationEvent::new(result, timestamp()));
        }
    }

    fn push(&mut self, event: ConversationEvent) {
        self.history.push(ConversationEventWithConfig {
            event_id: self.stream.push_event(event.clone()),
            event,
            config: Arc::clone(&self.config),
        });
    }
}

/// Load a test fixture file as a binary resource named by `path`.
///
/// The file is read from `crates/jp_llm/tests/fixtures/{path}` and its type is
/// detected via `infer`.
pub(crate) fn fixture_resource(path: impl AsRef<Path>) -> Resource {
    let base = fixtures_dir();
    let full = base.join(path.as_ref());
    let data = std::fs::read(&full).unwrap_or_else(|e| {
        panic!("Failed to read test fixture {}: {e}", full.display());
    });

    let kind =
        infer::get(&data).unwrap_or_else(|| panic!("Could not detect type of {}", full.display()));
    let name = path.as_ref().display().to_string();

    Resource::blob(format!("file:///{name}"), data, kind.mime_type()).with_name(name)
}

/// The model a provider's API-route fixtures record against.
///
/// Owned by each provider, so the harness never carries a catalog of its own.
pub(crate) fn test_model_details(id: ProviderId) -> ModelDetails {
    provider_test_support(id).api().model()
}

/// The body of an insta snapshot, after its `---` delimited header.
///
/// Lines may end in `\r\n`: a Windows checkout converts the fixtures unless
/// told otherwise.
pub(crate) fn snapshot_body(raw: &str) -> Option<&str> {
    let mut offset = 0;
    let mut delimiters = 0;

    for line in raw.split_inclusive('\n') {
        offset += line.len();

        if line.trim_end_matches(['\r', '\n']) == "---" {
            delimiters += 1;
            if delimiters == 2 {
                return Some(&raw[offset..]);
            }
        } else if delimiters == 0 {
            // The header has to open the file.
            return None;
        }
    }

    None
}

/// Reduce a recorded conversation to what two billing routes must agree on.
///
/// Kept: the order and kind of events, what the user asked, which tools were
/// called, what they returned, and which call each result answers.
///
/// Dropped, since two runs never share them:
///
/// - Timestamps and provider metadata.
/// - The model's wording, reasoning, structured answers, and chosen tool
///   arguments; only the kind of answer is kept.
/// - Config deltas, which the harness writes when it points a route at its own
///   model.
/// - Tool call ids, which the host mints; they are numbered instead, so a
///   result answering the wrong call still shows.
///
/// A run of answers of one kind is collapsed into one, since the model decides
/// how many items to split its answer into.
pub(crate) fn project_conversation(conversation: &Value) -> Value {
    let mut events: Vec<Value> = vec![];

    for event in conversation
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(projected) = project_event(event) else {
            continue;
        };

        if projected.get("type") == Some(&Value::from("chat_response"))
            && events.last() == Some(&projected)
        {
            continue;
        }

        events.push(projected);
    }

    let mut events = Value::Array(events);
    number_ids(&mut events, &["id"]);

    events
}

/// One event as [`project_conversation`] keeps it, or `None` when dropped.
fn project_event(event: &Value) -> Option<Value> {
    let kind = event.get("type")?.as_str()?;
    let mut kept = Map::new();
    kept.insert("type".to_owned(), Value::from(kind));

    let copy = |kept: &mut Map<String, Value>, keys: &[&str]| {
        for key in keys {
            if let Some(value) = event.get(*key) {
                kept.insert((*key).to_owned(), value.clone());
            }
        }
    };

    match kind {
        "config_delta" => return None,

        // Reasoning is optional output: whether the model summarizes its
        // thinking at all varies between runs.
        "chat_response" if event.get("reasoning").is_some() => return None,

        "chat_response" => {
            let variant = ["message", "data"]
                .into_iter()
                .find(|key| event.get(*key).is_some())
                .unwrap_or("unknown");
            kept.insert("variant".to_owned(), Value::from(variant));
        }

        "chat_request" => copy(&mut kept, &["content", "schema"]),
        "tool_call_request" => copy(&mut kept, &["id", "name"]),
        "tool_call_response" => copy(&mut kept, &["id", "content", "is_error"]),
        _ => copy(&mut kept, &["id"]),
    }

    Some(Value::Object(kept))
}

/// Unreachable MCP endpoint passed to replayed agent runs, which never contact
/// the tool host.
///
/// A route served through an agent (Claude Code) executes tool calls itself,
/// through the MCP endpoint in the query's context, rather than handing them
/// back to JP.
/// A replay never reaches that endpoint: the recording holds the agent's side
/// of the exchange, results included.
pub(crate) const UNREACHABLE_TOOL_HOST: &str = "http://127.0.0.1:1/mcp";

/// Callback that returns the stub tool host's result for a tool call given the
/// tool name.
///
/// `Err` is reported to the agent as a failed call.
pub(crate) type ToolAnswer = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Serve `tools` as a stub MCP server on a loopback port, answering every call
/// with `answer`.
///
/// Recording an agent route needs a server at the query's MCP endpoint which
/// lists the query's tools and answers every call.
/// The server speaks the simplest form of MCP's Streamable HTTP transport:
/// every request carries one JSON-RPC message and gets one JSON body back.
/// It runs until the process exits.
///
/// # Panics
///
/// Panics when no loopback port can be bound.
pub(crate) async fn start_tool_host(tools: &[ToolDefinition], answer: ToolAnswer) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port for the tool host");
    let url = format!("http://{}/mcp", listener.local_addr().unwrap())
        .parse()
        .expect("a loopback URL");

    let tools: Arc<[Value]> = tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.docs.schema_description().unwrap_or_default(),
                "inputSchema": tool.parameters,
            })
        })
        .collect();

    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(serve_tool_host(client, tools.clone(), answer.clone()));
        }
    });

    url
}

async fn serve_tool_host(client: TcpStream, tools: Arc<[Value]>, answer: ToolAnswer) {
    let mut client = BufReader::new(client);
    while let Some((_, body)) = read_http_request(&mut client).await {
        let response = match serde_json::from_slice::<Value>(&body) {
            Ok(message) => match tool_host_reply(&message, &tools, &answer) {
                Some(reply) => http_response("200 OK", &reply.to_string()),
                // A JSON-RPC notification takes an empty `202`.
                None => http_response("202 Accepted", ""),
            },
            // Anything that is not a JSON-RPC message, such as a `GET` opening
            // a server-sent event stream, is refused.
            Err(_) => http_response("405 Method Not Allowed", ""),
        };
        if client.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// The JSON-RPC response to an MCP request, or `None` for a notification.
fn tool_host_reply(message: &Value, tools: &[Value], answer: &ToolAnswer) -> Option<Value> {
    let id = message.get("id")?;
    let result = match message["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "jp", "version": "0.0.0"},
        }),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            let (text, is_error) = match answer(name) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        // `ping`, and any method a test has no reason to answer.
        _ => json!({}),
    };

    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn http_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Read the request line and body of one HTTP/1.1 request, or `None` at the end
/// of the stream.
pub(crate) async fn read_http_request(
    stream: &mut BufReader<TcpStream>,
) -> Option<(String, Vec<u8>)> {
    let mut first = String::new();
    let mut body_size = 0_usize;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if first.is_empty() {
            first = line.to_owned();
            continue;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            body_size = value.trim().parse().ok()?;
        }
    }

    let mut body = vec![0; body_size];
    stream.read_exact(&mut body).await.ok()?;
    Some((first, body))
}
