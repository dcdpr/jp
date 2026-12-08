use std::{env, panic, path::Path, sync::Arc};

use chrono::{TimeZone as _, Utc};
use futures::TryStreamExt as _;
use jp_attachment::Attachment;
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
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, EventKind, ToolCallResponse},
    stream::ConversationEventWithConfig,
    thread::{Thread, ThreadBuilder},
};
use jp_test::mock::{Snap, Vcr};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Map, Value};

use crate::{
    error::StreamErrorKind,
    event::{Event, FinishReason},
    event_builder::EventBuilder,
    model::ModelDetails,
    provider::tests::test_support::{ProviderTestRoute, number_ids, provider_test_support},
    query::{ChatQuery, Truncation},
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

    /// Add an attachment to the thread.
    pub fn attachment(mut self, attachment: Attachment) -> Self {
        if let Self::Chat { query, .. } = &mut self {
            query.thread.attachments.push(attachment);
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

#[expect(clippy::too_many_lines)]
pub async fn run_chat_completion_mode(
    test_name: impl AsRef<str>,
    provider_id: ProviderId,
    mut config: LlmProviderConfig,
    requests: Vec<TestRequest>,
    mode: ProviderTestMode,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let support = provider_test_support(provider_id);
    let subscription = mode == ProviderTestMode::Subscription;

    // A provider billed one way has no second route to record, so its
    // subscription suite is skipped rather than failed.
    let route: &dyn ProviderTestRoute = match mode {
        ProviderTestMode::Api => support.api(),
        ProviderTestMode::Subscription => match support.subscription() {
            Some(route) => route,
            None => return Ok(()),
        },
    };

    let vcr = Vcr::new(record_upstream(provider_id, mode, route, &config))
        .with_fixture_suffix(&fixture_dir(provider_id, mode));

    vcr.cassette(
        test_name.as_ref(),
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
            let has_chat_request = requests
                .iter()
                .any(|v| matches!(v, TestRequest::Chat { .. }));
            let has_model_details_request = requests
                .iter()
                .any(|v| matches!(v, TestRequest::ModelDetails { .. }));
            let has_models_request = requests
                .iter()
                .any(|v| matches!(v, TestRequest::Models { .. }));

            // Tracked to save in a snapshot at the end of the test for easier
            // debugging.
            let mut conversation_stream = None;

            let mut all_events = vec![];
            let mut raw_events: Vec<Vec<Event>> = vec![];
            let mut history = vec![];
            let mut model_details = vec![];
            let mut models = vec![];
            let mut refusals = vec![];
            let mut model_lookups = vec![];
            let redact = |text: String| text.replace(&url, "[base_url]");

            for (index, mut request) in requests.into_iter().enumerate() {
                all_events.push(vec![]);
                raw_events.push(vec![]);

                if let TestRequest::ToolCallResponse {
                    result,
                    panic_on_missing_request,
                } = request
                {
                    request = TestRequest::func(move |history| {
                        let last = match history.last() {
                            Some(event) => event,
                            None if panic_on_missing_request => {
                                panic!(
                                    "`ToolCallResponse` must be preceded by a `ToolCallRequest`: \
                                     {history:#?}"
                                )
                            }
                            None => return None,
                        };

                        let tool_call = match last.as_tool_call_request() {
                            Some(tool_call) => tool_call,
                            None if panic_on_missing_request => {
                                panic!(
                                    "`ToolCallResponse` must be preceded by a `ToolCallRequest`: \
                                     {history:#?}. Last: {last:#?}"
                                )
                            }
                            None => return None,
                        };

                        Some(TestRequest::chat(provider_id).event(ToolCallResponse {
                            id: tool_call.id.clone(),
                            result,
                        }))
                    });
                }

                let mut maybe_request = Some(request);
                while let Some(TestRequest::Func(func)) = maybe_request {
                    maybe_request = func(&history);
                }

                request = match maybe_request {
                    Some(request) => request,
                    // If the request is `None`, The user decided not to execute
                    // this test request, so we skip it.
                    None => continue,
                };

                // A second billing route reaches its own model catalog, so its
                // fixtures record against the model that route serves.
                if subscription && matches!(&request, TestRequest::Chat { .. }) {
                    let model = route.model();
                    request = request.model(model.id.clone()).model_details(model);
                }

                if let TestRequest::Chat { model, query, .. } = &request {
                    support.assert_rewrite_preserves_meaning(model, query.clone());
                }

                let config = Arc::new(match &request {
                    TestRequest::Chat { query, .. } | TestRequest::Refused { query, .. } => {
                        query.thread.events.config().unwrap().to_partial()
                    }
                    TestRequest::Models { .. }
                    | TestRequest::ModelDetails { .. }
                    | TestRequest::ModelLookup { .. } => PartialAppConfig::empty(),
                    TestRequest::ToolCallResponse { .. } | TestRequest::Func(_) => {
                        unreachable!("resolved at start of loop")
                    }
                });

                // 1. First, we append the new conversation events to the
                //    history.
                if let Some(thread) = request.as_thread() {
                    history.extend(
                        thread
                            .events
                            .clone()
                            .into_iter()
                            .map(|mut v| {
                                v.event.timestamp =
                                    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
                                v
                            })
                            .collect::<Vec<_>>(),
                    );
                }

                // 2. Then, we create a new eventstream with the history.
                if let Some(thread) = request.as_thread_mut() {
                    thread.events.clear();
                    thread.events.extend(history.clone());
                    conversation_stream = Some(thread.events.clone());
                }

                // 3. Then we run the query, and collect the new events.
                match request {
                    TestRequest::Chat {
                        model,
                        query,
                        assert,
                        assert_history,
                    } => {
                        let tools = query.tools.clone();
                        let events: Vec<Event> = provider
                            .chat_completion_stream(&model, query)
                            .await
                            .unwrap()
                            .try_collect()
                            .await
                            .unwrap();

                        // Capture the raw provider event stream before it's
                        // consumed by EventBuilder. This makes provider-level
                        // misbehavior (duplicate flushes, mis-ordered events)
                        // visible in snapshots — the `all_events` output
                        // below only sees what `handle_flush` produced and
                        // therefore filters out idempotent duplicates.
                        raw_events[index] = events.clone();

                        let stream = conversation_stream
                            .as_mut()
                            .expect("Chat request always sets conversation_stream");
                        let mut builder = EventBuilder::new();

                        for llm_event in events {
                            match llm_event {
                                Event::Part {
                                    index: idx,
                                    part,
                                    metadata,
                                } => {
                                    builder.handle_part(idx, part, metadata);
                                }
                                Event::Flush {
                                    index: idx,
                                    metadata,
                                } => {
                                    let flushed = builder
                                        .handle_flush(idx, metadata)
                                        .expect("tool call arguments are a JSON object");
                                    if let Some(mut event) = flushed {
                                        // Normalize timestamp for deterministic snapshots.
                                        event.timestamp =
                                            Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

                                        all_events[index].push(TestEvent::Flushed(event.clone()));

                                        history.push(ConversationEventWithConfig {
                                            event_id: stream.push_event(event.clone()),
                                            event,
                                            config: Arc::clone(&config),
                                        });
                                    }
                                }
                                Event::Patch(_)
                                | Event::KeepAlive
                                | Event::ToolCallPending { .. }
                                | Event::ToolCallPendingEnd { .. }
                                | Event::Notice(_) => {}
                                Event::Finished(reason) => {
                                    for mut event in builder.drain() {
                                        event.timestamp =
                                            Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

                                        all_events[index].push(TestEvent::Flushed(event.clone()));

                                        history.push(ConversationEventWithConfig {
                                            event_id: stream.push_event(event.clone()),
                                            event,
                                            config: Arc::clone(&config),
                                        });
                                    }

                                    all_events[index].push(TestEvent::Finished(reason));
                                }
                            }
                        }

                        // A turn that decodes no events satisfies every
                        // per-event assertion vacuously, so it would pass
                        // whatever the provider sent. A provider answering a
                        // chat request owes at least one event.
                        assert!(
                            !all_events[index].is_empty(),
                            "request {index} produced no events; the provider answered with \
                             nothing this build could decode"
                        );

                        if recording {
                            assert_tool_calls_match_schema(&tools, &all_events[index]);
                        }
                        assert(&all_events);
                        assert_history(&history);
                    }
                    TestRequest::Models { assert } => {
                        let value = provider.models().await.unwrap();
                        models.extend(value);
                        assert(&models);
                    }
                    TestRequest::ModelDetails { name, assert } => {
                        let name: Name = name.parse().unwrap();
                        let value = provider.model_details(&name).await.unwrap();
                        model_details.push(value);
                        assert(&model_details);
                    }
                    TestRequest::Refused {
                        model,
                        query,
                        assert,
                    } => {
                        let refusal = match provider.chat_completion_stream(&model, query).await {
                            Err(error) => TestRefusal::Request(redact(error.to_string())),
                            Ok(stream) => match stream.try_collect::<Vec<_>>().await {
                                Err(error) => TestRefusal::Stream {
                                    kind: error.kind,
                                    message: redact(error.message().to_owned()),
                                },
                                Ok(_) => TestRefusal::Answered,
                            },
                        };
                        assert(&refusal);
                        refusals.push(refusal);
                    }
                    TestRequest::ModelLookup { name, assert } => {
                        let name: Name = name.parse().unwrap();
                        let result = provider
                            .model_details(&name)
                            .await
                            .map_err(|error| redact(error.to_string()));
                        assert(&result);
                        model_lookups.push(result);
                    }
                    TestRequest::ToolCallResponse { .. } | TestRequest::Func(_) => {
                        unreachable!("resolved at start of loop")
                    }
                }
            }

            let mut outputs = vec![];
            if has_chat_request {
                outputs.extend(vec![
                    ("", Snap::debug(all_events)),
                    ("raw_events", Snap::debug(raw_events)),
                    ("conversation_stream", {
                        // ConversationStream doesn't implement Serialize directly;
                        // decompose it via to_parts for the snapshot.
                        let snap_value = conversation_stream.as_ref().map(|s| {
                            let (config, mut events) = s.to_parts().unwrap();
                            // An entry ID is host-assigned randomness rather than
                            // anything the provider returned, so it is dropped
                            // instead of recorded: a placeholder would add a line
                            // per entry that only ever reads `[event_id]`.
                            //
                            // What the snapshot would have checked is asserted
                            // here instead, which is stricter than a placeholder
                            // — the redaction that produced one could not tell a
                            // missing key from a present one.
                            for event in &mut events {
                                let event =
                                    event.as_object_mut().expect("stored entry is an object");
                                let event_id = event.shift_remove("event_id");
                                assert!(
                                    event_id
                                        .as_ref()
                                        .and_then(|id| id.as_str())
                                        .is_some_and(|id| !id.is_empty()),
                                    "every stored entry carries a non-empty `event_id`, got \
                                     {event_id:?}"
                                );
                            }
                            serde_json::json!({ "base_config": config, "events": events })
                        });
                        Snap::json(snap_value)
                    }),
                ]);
            }

            if has_model_details_request {
                outputs.push(("model_details", Snap::debug(model_details)));
            }

            if has_models_request {
                outputs.push(("models", Snap::debug(models)));
            }

            if !refusals.is_empty() {
                outputs.push(("refusal", Snap::debug(refusals)));
            }

            if !model_lookups.is_empty() {
                outputs.push(("model_lookup", Snap::debug(model_lookups)));
            }

            outputs
        },
    )
    .await?;

    Ok(())
}

/// Load a test fixture file as a binary attachment.
///
/// The file is read from `crates/jp_llm/tests/fixtures/{path}` and its type is
/// detected via `infer`.
pub(crate) fn fixture_attachment(path: impl AsRef<Path>) -> Attachment {
    let base = jp_test::fixtures_dir();
    let full = base.join(path.as_ref());
    let data = std::fs::read(&full).unwrap_or_else(|e| {
        panic!("Failed to read test fixture {}: {e}", full.display());
    });

    let kind =
        infer::get(&data).unwrap_or_else(|| panic!("Could not detect type of {}", full.display()));
    let media_type = kind.mime_type();

    Attachment::binary(path.as_ref().display().to_string(), data, media_type)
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
