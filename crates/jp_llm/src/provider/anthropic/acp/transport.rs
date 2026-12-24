//! One isolated ACP connection per provider request.

use std::{
    collections::BTreeMap,
    env, fmt, fs,
    io::{self, Write as _},
    mem,
    ops::Range,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{TimeDelta, Utc};
use futures::{StreamExt as _, future::BoxFuture};
use jp_config::{assistant::request::CachePolicy, model::id::Name};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::{Notify, mpsc};
use tracing::{debug, info, instrument::WithSubscriber as _, warn};
use uuid::Uuid;

use super::{
    Error, cassette,
    context::{self, SessionContext},
    family_of, options, process,
    protocol::{AuthUpdate, SdkNotification, State},
    rpc::{Handler, Inbound, Peer, Request, RpcError, Tap},
    schema::{
        ClientCapabilities, InitializeRequest, InitializeResponse, LoadSessionRequest,
        LoadSessionResponse, NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse,
        ProtocolVersion, RequestPermissionRequest, SessionConfigKind, SessionConfigSelectOption,
        SessionNotification, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
        agent_method, client_method, offered_models,
    },
    subscription_model,
    transcript::{PreparedRequest, TitleRecord},
};
use crate::{
    error::{StreamError, StreamErrorKind},
    event::Event,
    model::ModelDetails,
    query::{ChatQuery, QueryContext},
    stream::EventStream,
};

/// Launch work independently of stream polling so MCP tools can complete while
/// the Host is processing their events.
/// Dropping the stream closes the channel and cancels the connection, including
/// the SDK-owned process group.
///
/// `connector` opens the connection: [`Installed`] in production.
pub(super) fn stream(
    model: &ModelDetails,
    query: ChatQuery,
    context: QueryContext,
    directory: Option<Utf8PathBuf>,
    connector: Arc<dyn Connector>,
) -> crate::error::Result<EventStream> {
    let cache = query.thread.events.config()?.assistant.request.cache;
    let prepared = PreparedRequest::new(model, query)?;
    let tools = prepared.tools.clone();
    if !tools.is_empty() && context.mcp_endpoint.is_none() {
        return Err(Error::ToolHostRequired.into());
    }
    Ok(async_stream::stream! {
    let (sender, mut receiver) = mpsc::channel(32);
    tokio::spawn(async move {
        let result = tokio::select! {
            biased;
            () = sender.closed() => return,
            result = run(prepared, context, tools, cache, directory, &*connector, sender.clone()) => result,
        };
        if let Err(error) = result {
            let error = match error {
                Error::Stream(error) => *error,
                error => StreamError::other(error.to_string()).with_source(error),
            };
            drop(sender.send(Err(error)).await);
        }
    }.with_current_subscriber());
    while let Some(event) = receiver.recv().await { yield event; }
    }
    .boxed())
}

// The requests JP issues, paired with the answers the adapter returns.
impl Request for InitializeRequest {
    const METHOD: &'static str = agent_method::INITIALIZE;

    type Response = InitializeResponse;
}

impl Request for NewSessionRequest {
    const METHOD: &'static str = agent_method::SESSION_NEW;

    type Response = NewSessionResponse;
}

impl Request for LoadSessionRequest {
    const METHOD: &'static str = agent_method::SESSION_LOAD;

    type Response = LoadSessionResponse;
}

impl Request for SetSessionConfigOptionRequest {
    const METHOD: &'static str = agent_method::SESSION_SET_CONFIG_OPTION;

    type Response = SetSessionConfigOptionResponse;
}

impl Request for PromptRequest {
    const METHOD: &'static str = agent_method::SESSION_PROMPT;

    type Response = PromptResponse;
}

/// Establishes one connection and runs it until the request sequence finishes.
///
/// [`Spawned`] is what production uses.
/// A test supplies `cassette::tests::test_support::Recorded`, which answers
/// from a recording over an in-memory pipe, so the same handler and foreground
/// run either way.
///
/// Consumed by connecting, since one of these describes one connection.
pub(super) trait Transport: Send {
    fn connect(
        self: Box<Self>,
        handler: Handler,
        foreground: Foreground,
    ) -> BoxFuture<'static, Result<(), RpcError>>;
}

/// Any closure with the right shape, so a test can script one inline rather
/// than declare a type for it.
impl<F> Transport for F
where
    F: FnOnce(Handler, Foreground) -> BoxFuture<'static, Result<(), RpcError>> + Send,
{
    fn connect(
        self: Box<Self>,
        handler: Handler,
        foreground: Foreground,
    ) -> BoxFuture<'static, Result<(), RpcError>> {
        (*self)(handler, foreground)
    }
}

/// The request sequence JP drives once the connection is up.
pub(super) type Foreground =
    Box<dyn FnOnce(Peer) -> BoxFuture<'static, Result<(), RpcError>> + Send>;

/// Prepares an ACP connection to Claude Code for a single request.
///
/// [`Installed`] spawns the adapter on `PATH`.
/// Tests substitute a recording or replaying connector so requests exercise the
/// same provider path without spawning a real process.
pub(super) trait Connector: Send + Sync + fmt::Debug {
    /// Prepare the connection for `prepared` under `login`.
    fn connect(
        &self,
        prepared: &PreparedRequest,
        context: &QueryContext,
        cache: CachePolicy,
        login: Option<&Utf8Path>,
    ) -> Result<Connection, Error>;
}

/// One prepared connection, ready for [`drive`].
pub(super) struct Connection {
    /// The transcript artifact the connection resumes from.
    pub(super) artifact: NativeArtifact,

    /// The adapter's environment, from which the session options derive.
    pub(super) environment: BTreeMap<String, String>,

    /// The JSON-RPC transport for the session.
    pub(super) transport: Box<dyn Transport>,
}

/// The installed `claude-agent-acp`, spawned once per request.
///
/// Records under `RECORD` into `tests/fixtures/acp/live.jsonl`.
#[derive(Debug)]
pub(super) struct Installed;

impl Connector for Installed {
    fn connect(
        &self,
        prepared: &PreparedRequest,
        context: &QueryContext,
        cache: CachePolicy,
        login: Option<&Utf8Path>,
    ) -> Result<Connection, Error> {
        let Launch {
            artifact,
            environment,
            command,
        } = launch(prepared, context, cache, login)?;

        Ok(Connection {
            artifact,
            environment,
            transport: Box::new(Spawned {
                command,
                tap: cassette::tap("live"),
            }),
        })
    }
}

/// Spawn the adapter and speak ACP over its stdio.
///
/// `tap` observes the conversation; [`cassette::tap`] supplies one that records
/// under `RECORD`, and an inert one otherwise.
pub(super) struct Spawned {
    pub(super) command: tokio::process::Command,
    pub(super) tap: Tap,
}

impl Transport for Spawned {
    fn connect(
        self: Box<Self>,
        handler: Handler,
        foreground: Foreground,
    ) -> BoxFuture<'static, Result<(), RpcError>> {
        Box::pin(process::run(self.command, self.tap, handler, foreground))
    }
}

fn decode<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(RpcError::into_internal_error)
}

async fn emit(
    sender: &mpsc::Sender<Result<Event, StreamError>>,
    events: Vec<Event>,
) -> Result<(), RpcError> {
    for event in events {
        sender
            .send(Ok(event))
            .await
            .map_err(|_| RpcError::internal_error().data("JP event receiver closed"))?;
    }
    Ok(())
}

fn record_failure(state: &Mutex<State>, error: StreamError) -> RpcError {
    let response = RpcError::into_internal_error(&error);
    state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .failure
        .get_or_insert(error);
    response
}

/// What a connection needs on disk and in the child's environment before it can
/// reach the adapter.
pub(super) struct Launch {
    /// The derived transcript the adapter resumes from, removed when dropped
    /// unless `JP_DEBUG` keeps it.
    pub(super) artifact: NativeArtifact,

    /// The environment the adapter is given, and that the session options are
    /// derived from.
    pub(super) environment: BTreeMap<String, String>,

    /// The adapter, ready to spawn.
    pub(super) command: tokio::process::Command,
}

/// Prepare one connection: write its transcript, build its environment, and
/// construct the command that would spawn the adapter.
///
/// `login_directory` is the Claude Code login a named subscription selects;
/// `None` uses the active login.
/// Otherwise reads `HOME` and `CLAUDE_CONFIG_DIR`, and writes into the
/// directory they name, so a caller that has no adapter to run should build its
/// own pieces rather than call this.
/// Also reads `JP_DEBUG`, which keeps the transcript after the request.
pub(super) fn launch(
    prepared: &PreparedRequest,
    context: &QueryContext,
    cache: CachePolicy,
    login_directory: Option<&Utf8Path>,
) -> Result<Launch, Error> {
    let directory = native_directory(login_directory)?;
    let project = project_name(context);
    let shell = env::var("SHELL").ok().and_then(|login| {
        context::claude_shell(&login, |name| {
            context::find_shell(name, env::var_os("PATH").as_deref())
        })
    });
    let session_context = context::gather(
        &context.root,
        login_directory,
        prepared.model.as_ref(),
        shell.as_deref(),
        &prepared.tools,
    );
    let artifact = NativeArtifact::write(
        prepared,
        &context.root,
        &directory,
        &project,
        keep_transcript(),
        session_context.as_ref(),
    )?;
    let mut environment = options::environment(prepared, cache);
    configure_storage_environment(
        &mut environment,
        env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
        &project,
        login_directory,
    );
    if let Some(shell) = &shell {
        environment.insert("CLAUDE_CODE_SHELL".into(), shell.to_string());
    }
    let mut command = process::command(login_directory)?;
    command.envs(&environment);

    Ok(Launch {
        artifact,
        environment,
        command,
    })
}

async fn run(
    prepared: PreparedRequest,
    context: QueryContext,
    tools: Vec<String>,
    cache: CachePolicy,
    login_directory: Option<Utf8PathBuf>,
    connector: &dyn Connector,
    sender: mpsc::Sender<Result<Event, StreamError>>,
) -> Result<(), Error> {
    let Connection {
        artifact,
        environment,
        transport,
    } = connector.connect(&prepared, &context, cache, login_directory.as_deref())?;

    drive(
        prepared,
        context,
        tools,
        environment,
        artifact,
        transport,
        sender,
    )
    .await
}

/// Route everything the adapter initiates into the shared translation state.
///
/// An error here ends the connection, which is how a revoked subscription stops
/// a prompt that is already streaming.
/// An error reported inside an SDK message, or a response that ends early (such
/// as a model fallback refusal), notifies `stop`.
/// Because the adapter can keep the `session/prompt` request open in both
/// cases, `drive` closes the connection instead of waiting for `session/prompt`
/// to return.
fn inbound(
    state: Arc<Mutex<State>>,
    sender: mpsc::Sender<Result<Event, StreamError>>,
    stop: Arc<Notify>,
) -> Handler {
    Box::new(move |message| {
        let state = state.clone();
        let sender = sender.clone();
        let stop = stop.clone();
        Box::pin(async move {
            let (Inbound::Notification { method, params } | Inbound::Request { method, params }) =
                message;

            if method == AuthUpdate::METHOD {
                let notification: AuthUpdate = decode(params)?;
                let mut locked = state.lock().unwrap_or_else(PoisonError::into_inner);
                locked.authenticated = notification.auth_status.is_subscription();
                if locked.live && !locked.authenticated {
                    return Err(RpcError::into_internal_error(Error::SubscriptionRequired));
                }
                return Ok(Value::Null);
            }

            if method == SdkNotification::METHOD {
                let notification: SdkNotification = decode(params)?;
                let (active, result, stopped) = {
                    let mut locked = state.lock().unwrap_or_else(PoisonError::into_inner);
                    let active =
                        locked.live && locked.session.as_ref() == Some(&notification.session_id);
                    let result = locked.sdk(notification);
                    (active, result, locked.stopped)
                };
                let mut events = result.map_err(|error| {
                    let response = record_failure(&state, error);
                    stop.notify_one();
                    response
                })?;
                // Non-rendered SDK updates still prove the connection is active.
                if active && events.is_empty() {
                    events.push(Event::KeepAlive);
                }
                emit(&sender, events).await?;
                // Wake the driver only once the final events are queued, so
                // closing the connection cannot drop them.
                if stopped {
                    stop.notify_one();
                }
                return Ok(Value::Null);
            }

            if method == client_method::SESSION_UPDATE {
                let notification: SessionNotification = decode(params)?;
                let active = {
                    let mut locked = state.lock().unwrap_or_else(PoisonError::into_inner);
                    let active =
                        locked.live && locked.session.as_ref() == Some(&notification.session_id);
                    locked.observe(notification);
                    active
                };
                if active {
                    emit(&sender, vec![Event::KeepAlive]).await?;
                }
                return Ok(Value::Null);
            }

            if method == client_method::SESSION_REQUEST_PERMISSION {
                let request: RequestPermissionRequest = decode(params)?;
                let (response, events) = state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .permission(request)
                    .map_err(RpcError::into_internal_error)?;
                emit(&sender, events).await?;
                return serde_json::to_value(response).map_err(RpcError::into_internal_error);
            }

            // The adapter reports more than JP reads, and answering an unknown
            // request with null is friendlier than failing the connection.
            debug!(%method, "Ignoring unhandled ACP message");
            Ok(Value::Null)
        })
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "The session setup is one ordered sequence; splitting it hides the order"
)]
pub(super) async fn drive(
    prepared: PreparedRequest,
    context: QueryContext,
    tools: Vec<String>,
    environment: BTreeMap<String, String>,
    artifact: NativeArtifact,
    transport: Box<dyn Transport>,
    sender: mpsc::Sender<Result<Event, StreamError>>,
) -> Result<(), Error> {
    let state = Arc::new(Mutex::new(State::new(
        prepared.model.clone(),
        tools.iter().cloned(),
        prepared.schema.is_some(),
    )));
    let stop = Arc::new(Notify::new());
    let handler = inbound(state.clone(), sender.clone(), stop.clone());
    let foreground_state = state.clone();
    let heartbeat = sender.clone();
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            let init = peer
                .request(InitializeRequest {
                    protocol_version: ProtocolVersion::V1,
                    client_capabilities: ClientCapabilities::default(),
                })
                .await?;
            if init.protocol_version != ProtocolVersion::V1
                || (!tools.is_empty() && !init.agent_capabilities.mcp_capabilities.http)
            {
                return Err(RpcError::into_internal_error(
                    Error::InitializationCapabilities,
                ));
            }
            let servers = if tools.is_empty() {
                vec![]
            } else {
                vec![
                    json!({"type":"http","name":"jp","url":context.mcp_endpoint.as_ref().expect("tool host validated").as_str(),"headers":[]}),
                ]
            };
            let options = options::metadata(&prepared, &environment)
                .map_err(RpcError::into_internal_error)?;
            let (session, offers) = if let Some(id) = artifact.session {
                if !init.agent_capabilities.load_session {
                    return Err(RpcError::into_internal_error(
                        Error::HistoryLoadingUnsupported,
                    ));
                }
                let request: LoadSessionRequest = serde_json::from_value(
                    json!({"sessionId":id,"cwd":context.root,"mcpServers":servers,"_meta":options}),
                )
                .map_err(RpcError::into_internal_error)?;
                let response = peer.request(request).await?;
                (
                    id.to_string().into(),
                    offered_models(&response.config_options),
                )
            } else {
                let request: NewSessionRequest = serde_json::from_value(
                    json!({"cwd":context.root,"mcpServers":servers,"_meta":options}),
                )
                .map_err(RpcError::into_internal_error)?;
                let response = peer.request(request).await?;
                (
                    response.session_id,
                    offered_models(&response.config_options),
                )
            };
            // Fail the request when Claude Code does not offer the requested
            // model rather than falling back to another model in its family.
            let model = subscription_model(&prepared.model, &offers).map_err(|error| {
                record_failure(
                    &foreground_state,
                    StreamError::new(StreamErrorKind::UnknownModel, error.to_string())
                        .with_source(error),
                )
            })?;
            for (config_id, value) in [("model", model.as_str()), ("mode", "default")] {
                let request: SetSessionConfigOptionRequest = serde_json::from_value(
                    json!({"sessionId":session,"configId":config_id,"value":value}),
                )
                .map_err(RpcError::into_internal_error)?;
                let response = peer.request(request).await.map_err(|source| {
                    if config_id != "model" {
                        return source;
                    }
                    record_failure(
                        &foreground_state,
                        model_selection_failure(&prepared.model, source),
                    )
                })?;
                // Claude Code can normalize a model alias to a canonical identifier.
                let applied = response.config_options.iter().any(|option| option.id.0 == config_id
                && matches!(&option.kind, SessionConfigKind::Select { current_value, .. } if
                    (config_id == "model" && !current_value.0.is_empty()) || current_value.0 == value));
                if !applied {
                    return Err(RpcError::into_internal_error(Error::SettingNotApplied {
                        setting: config_id.into(),
                    }));
                }
            }
            {
                let mut state = foreground_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if !state.authenticated {
                    return Err(RpcError::into_internal_error(Error::SubscriptionRequired));
                }
                state.session = Some(session.clone());
                state.live = true;
            }
            let prompt = prepared
                .prompt
                .iter()
                .map(|text| json!({"type":"text","text":text}))
                .collect::<Vec<_>>();
            let request: PromptRequest =
                serde_json::from_value(json!({"sessionId":session,"prompt":prompt}))
                    .map_err(RpcError::into_internal_error)?;
            peer.request(request).await?;
            let events = {
                let mut state = foreground_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state
                    .final_events
                    .take()
                    .ok_or_else(|| RpcError::into_internal_error(Error::MissingSdkResult))?
            };
            emit(&sender, events).await
        })
    });
    let result = transport.connect(handler, foreground);
    tokio::pin!(result);
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            // Poll `stop` before `result` so an early stop (such as a fallback
            // refusal) takes precedence even if the `session/prompt` response
            // is already ready.
            biased;
            () = stop.notified() => {
                // Neither a notification handler error nor an early stop
                // terminates the adapter's `session/prompt` request. Returning
                // here drops the connection and terminates the adapter's
                // process group.
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                debug!(usage = %state.usage_snapshot(), "Claude ACP usage snapshot");
                state.live = false;
                // When `failure` is `None`, the handler stopped the request
                // intentionally after queuing its final events.
                return match state.failure.take() {
                    Some(error) => Err(Error::Stream(Box::new(error))),
                    None => Ok(()),
                };
            }
            result = &mut result => {
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                debug!(usage = %state.usage_snapshot(), "Claude ACP usage snapshot");
                if let Some(error) = state.failure.take() {
                    return Err(Error::Stream(Box::new(error)));
                }
                return result.map_err(|error| {
                    // If the prompt RPC fails without emitting an SDK result,
                    // surface any pending `server_error` as a transient stream
                    // error instead of a generic protocol error.
                    let Some(reported) = state.take_server_error() else {
                        return Error::Protocol(error);
                    };
                    warn!(%error, "Claude ACP connection failed after a server_error.");
                    Error::Stream(Box::new(reported))
                });
            },
            _ = tick.tick() => {
                // Anthropic can buffer an entire argument value. Keep the same
                // liveness policy as the API-key route while that block is open.
                let pending = state.lock().unwrap_or_else(PoisonError::into_inner).has_tool_activity();
                if pending {
                    emit(&heartbeat, vec![Event::KeepAlive]).await.map_err(Error::Protocol)?;
                }
            }
        }
    }
}

/// Cooldown duration for a login after Claude Code refuses to select a model.
///
/// The refusal reports no reset timestamp, and the error text does not
/// distinguish an exhausted quota from a short-lived rate limit.
/// Keep the cooldown short: a brief cooldown risks one extra retry against a
/// still-limited login, whereas a long cooldown can route the model to a paid
/// API key in the fallback chain.
pub(super) const MODEL_REFUSAL_COOLDOWN: TimeDelta = TimeDelta::minutes(5);

/// Classify Claude Code's refusal to select `model`.
///
/// A rate-limit refusal is treated as a subscription exhaustion for
/// [`MODEL_REFUSAL_COOLDOWN`], scoped to the model family of `model`: the limit
/// applies to every model of that family, the login remains available for other
/// families, and another credential in the fallback chain can serve the family.
/// A model outside the known families exhausts the whole account.
/// A server error is transient, retried on the same credential.
fn model_selection_failure(model: &Name, source: RpcError) -> StreamError {
    let unknown = refuses_unknown_model(&source);
    let rate_limited = refuses_rate_limited_model(&source);
    let server_error = refuses_with_server_error(&source);
    let error = Error::ModelSelection {
        model: model.clone(),
        source,
    };
    let failure = if unknown {
        StreamError::new(StreamErrorKind::UnknownModel, error.to_string())
    } else if server_error {
        StreamError::transient(error.to_string())
    } else if rate_limited {
        StreamError::subscription_exhausted(
            error.to_string(),
            Some(Utc::now() + MODEL_REFUSAL_COOLDOWN),
            family_of(model).map(ToOwned::to_owned),
        )
    } else {
        StreamError::new(StreamErrorKind::Other, error.to_string())
    };
    failure.with_source(error)
}

/// Check whether a `model` config-option RPC error indicates an unknown model.
///
/// Claude Code reports unknown models as a generic internal error whose
/// `data.details` field matches `"Model '<name>' not found"`.
pub(super) fn refuses_unknown_model(error: &RpcError) -> bool {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("details"))
        .and_then(Value::as_str)
        .is_some_and(|details| details.starts_with("Model '") && details.ends_with("' not found"))
}

/// Check whether a `model` config-option RPC error indicates an account rate
/// limit for the selected model.
///
/// Claude Code probes the model on selection and surfaces the API error in
/// `data.details` (for example, `"API error: 429 This request would exceed your
/// account's rate limit. ..."`).
/// Other 429 responses, such as per-minute token limits, do not match.
pub(super) fn refuses_rate_limited_model(error: &RpcError) -> bool {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("details"))
        .and_then(Value::as_str)
        .is_some_and(|details| {
            details.starts_with("API error: 429 ")
                && details.contains("would exceed your account's rate limit")
        })
}

/// HTTP 5xx status codes treated as retryable server errors.
const SERVER_ERROR_STATUSES: Range<u16> = 500..600;

/// Check whether a `model` config-option RPC error reports a server error from
/// the API, such as `"API error: 529 Overloaded · model not changed"`.
///
/// Claude Code probes the model on selection and surfaces the API's HTTP status
/// in `data.details`; any 5xx status matches.
pub(super) fn refuses_with_server_error(error: &RpcError) -> bool {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("details"))
        .and_then(Value::as_str)
        .and_then(|details| details.strip_prefix("API error: "))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|status| status.parse::<u16>().ok())
        .is_some_and(|status| SERVER_ERROR_STATUSES.contains(&status))
}

/// Fetch the `model` select options offered by the adapter for
/// `login_directory`.
///
/// Opens a session without sending a prompt, so it consumes no subscription
/// quota.
/// The session is stored under a dedicated `jp-models` project directory
/// separate from conversation sessions.
pub(super) async fn list_models(
    login_directory: Option<&Utf8Path>,
) -> Result<Vec<SessionConfigSelectOption>, Error> {
    let mut environment = BTreeMap::new();
    configure_storage_environment(
        &mut environment,
        env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
        "jp-models",
        login_directory,
    );
    let mut command = process::command(login_directory)?;
    command.envs(&environment);

    let cwd = Utf8PathBuf::from_path_buf(env::temp_dir()).map_err(|_| Error::NativeDirectory)?;
    models(
        Box::new(Spawned {
            command,
            tap: cassette::tap("models"),
        }),
        &cwd,
    )
    .await
}

/// Open a session over `transport` and return the options for its `model`
/// setting.
///
/// Any requests initiated by the adapter are acknowledged with `null` and
/// otherwise ignored.
pub(super) async fn models(
    transport: Box<dyn Transport>,
    cwd: &Utf8Path,
) -> Result<Vec<SessionConfigSelectOption>, Error> {
    let listed: Arc<Mutex<Vec<SessionConfigSelectOption>>> = Arc::default();
    let handler: Handler = Box::new(|_| Box::pin(async { Ok(Value::Null) }));
    let foreground: Foreground = {
        let listed = listed.clone();
        let cwd = cwd.to_owned();
        Box::new(move |peer| {
            Box::pin(async move {
                let init = peer
                    .request(InitializeRequest {
                        protocol_version: ProtocolVersion::V1,
                        client_capabilities: ClientCapabilities::default(),
                    })
                    .await?;
                if init.protocol_version != ProtocolVersion::V1 {
                    return Err(RpcError::into_internal_error(
                        Error::InitializationCapabilities,
                    ));
                }

                let session = peer
                    .request(NewSessionRequest {
                        cwd: cwd.into_string(),
                        mcp_servers: vec![],
                        meta: None,
                    })
                    .await?;

                *listed.lock().unwrap_or_else(PoisonError::into_inner) =
                    offered_models(&session.config_options);
                Ok(())
            })
        })
    };

    transport
        .connect(handler, foreground)
        .await
        .map_err(Error::Protocol)?;

    Ok(mem::take(
        &mut *listed.lock().unwrap_or_else(PoisonError::into_inner),
    ))
}

fn configure_storage_environment(
    environment: &mut BTreeMap<String, String>,
    configured: Option<&str>,
    project: &str,
    login_directory: Option<&Utf8Path>,
) {
    environment.extend(process::login_environment(login_directory));
    // Setting CLAUDE_CONFIG_DIR can select a different Keychain entry even
    // when it names the default directory. Preserve the login environment.
    // Without an explicit config directory, resume finds our file by ID.
    if configured.is_some() || login_directory.is_some() {
        environment.insert("CLAUDE_CODE_PROJECT_DIR_NAME".into(), project.into());
    }
}

fn project_name(context: &QueryContext) -> String {
    if let Some(invocation) = &context.invocation {
        let name = format!(
            "jp-{}-{}",
            invocation.conversation_id, invocation.workspace_id
        );
        if name.len() <= 64
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return name;
        }
        return format!(
            "jp-{}",
            &format!("{:x}", Sha256::digest(name.as_bytes()))[..48]
        );
    }
    // Auxiliary requests have no conversation binding; their session files
    // remain independent even when they share this storage directory.
    format!(
        "jp-aux-{}",
        &format!("{:x}", Sha256::digest(context.root.as_str().as_bytes()))[..48]
    )
}

fn native_directory(configured: Option<&Utf8Path>) -> Result<Utf8PathBuf, Error> {
    let directory = configured
        .map(|path| path.as_str().to_owned())
        .map_or_else(|| env::var("CLAUDE_CONFIG_DIR"), Ok)
        .or_else(|_| {
            #[cfg(windows)]
            let home = env::var("USERPROFILE").or_else(|_| env::var("HOME"));
            #[cfg(not(windows))]
            let home = env::var("HOME");
            home.map(|home| format!("{home}/.claude"))
        })
        .map(Utf8PathBuf::from)
        .map_err(|_| Error::NativeDirectory)?;
    if !directory.is_absolute() {
        return Err(Error::NativeDirectory);
    }
    Ok(directory)
}

/// Whether `JP_DEBUG` asks for the derived transcript to outlive the request.
///
/// The transcript is the only record of what JP handed Claude Code, so keeping
/// it is what lets a debugging session compare it with the conversation.
/// Read the same way `jp` reads the variable: only `1` and `true` turn it on.
fn keep_transcript() -> bool {
    env::var("JP_DEBUG")
        .as_deref()
        .is_ok_and(|value| value == "1" || value == "true")
}

/// The transcript a connection resumes from.
///
/// `session` decides which request JP opens with: `session/load` when there is
/// one to resume, `session/new` otherwise.
/// `path` is the file removed when this is dropped: `None` when nothing was
/// written, or when the file is kept for debugging.
pub(super) struct NativeArtifact {
    pub(super) session: Option<Uuid>,
    pub(super) path: Option<Utf8PathBuf>,
}

impl NativeArtifact {
    /// Write the transcript under `directory`.
    ///
    /// With `keep`, a fully written file stays on disk after the request and
    /// its path is logged at `info`; otherwise the path is logged at `debug`
    /// and the file is removed on drop.
    /// A write that fails partway removes the file either way.
    ///
    /// With a `context`, the first prompt in the transcript carries the context
    /// records Claude Code would have added after it.
    fn write(
        prepared: &PreparedRequest,
        root: &Utf8Path,
        directory: &Utf8Path,
        project: &str,
        keep: bool,
        context: Option<&SessionContext>,
    ) -> Result<Self, Error> {
        if prepared.history.is_empty() {
            return Ok(Self::resume(None));
        }
        if !root.is_absolute() {
            return Err(Error::NativeDirectory);
        }
        let directory = directory.join("projects").join(project);
        fs::create_dir_all(&directory).map_err(Error::NativeIo)?;
        let session = Uuid::new_v4();
        let path = directory.join(format!("{session}.jsonl"));
        let mut file = open_private(&path, fs::OpenOptions::new().write(true).create_new(true))
            .map_err(Error::NativeIo)?;
        // Cleanup stays armed until the write succeeds, so a failure never
        // leaves a truncated transcript behind, even under `keep`.
        let mut artifact = Self {
            session: Some(session),
            path: Some(path.clone()),
        };
        let records = prepared
            .records(session, root, Utc::now(), context)
            .map_err(Error::NativeJson)?;
        for record in &records {
            serde_json::to_writer(&mut file, record).map_err(Error::NativeJson)?;
            file.write_all(b"\n").map_err(Error::NativeIo)?;
        }
        // Append a `custom-title` record at the end of the transcript (where
        // Claude Code writes its own title records) so the adapter does not
        // make a background Haiku request to generate a session title.
        serde_json::to_writer(&mut file, &TitleRecord::new(session)).map_err(Error::NativeJson)?;
        file.write_all(b"\n").map_err(Error::NativeIo)?;
        file.flush().map_err(Error::NativeIo)?;
        if keep {
            artifact.path = None;
            info!(%path, "Keeping the derived Claude transcript because JP_DEBUG is set.");
        } else {
            debug!(%path, "Wrote the derived Claude transcript.");
        }
        Ok(artifact)
    }
}

impl NativeArtifact {
    /// Create an artifact without writing a transcript file, optionally
    /// resuming `session`.
    pub(super) const fn resume(session: Option<Uuid>) -> Self {
        Self {
            session,
            path: None,
        }
    }
}

/// Owner read and write only: a transcript holds the conversation.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

/// Open `path` with `options`, creating it readable and writable only by its
/// owner (`0o600` on Unix).
fn open_private(path: &Utf8Path, options: &mut fs::OpenOptions) -> io::Result<fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(PRIVATE_FILE_MODE);
    }
    options.open(path)
}

impl Drop for NativeArtifact {
    fn drop(&mut self) {
        if let Some(path) = &self.path
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            warn!(%error, %path, "Could not remove derived Claude transcript");
        }
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
