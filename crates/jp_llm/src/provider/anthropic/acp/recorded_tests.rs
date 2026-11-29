//! The subscription conversation, recorded once and replayed thereafter.
//!
//! Without `RECORD`, these replay `tests/fixtures/acp/live.jsonl`: no adapter
//! is spawned, no allowance is spent, and a missing recording fails rather than
//! passing quietly.
//! With `RECORD=1` they reach the installed runtime, measure what its caching
//! actually does, and write the recording back.
//! Same switch and same fixture root as the workspace's HTTP cassettes.
//!
//! The recording is the only non-circular evidence that [`super::schema`]
//! spells the protocol's field names correctly: those types are written by
//! hand, and a fixture written from the same reading of the spec would agree
//! with them whether or not the adapter does.
//!
//! `live.jsonl` does not cover a tool host, so it has no
//! `session/request_permission` requests or tool-call session updates.
//! Capturing those requires a recording with tools enabled: `cut_off_tests`
//! records against a stub tool server, and `RECORD=1 jp query` records against
//! the JP MCP Host.

use std::{
    collections::BTreeMap,
    env, fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use camino::{Utf8Path, Utf8PathBuf};
use datetime_literal::datetime;
use jp_attachment::Attachment;
use jp_config::{AppConfig, assistant::request::CachePolicy, model::parameters::ReasoningConfig};
use jp_conversation::{
    ConversationStream,
    event::{ChatRequest, ChatResponse, ConversationEvent},
    thread::ThreadBuilder,
};
use jp_credentials::{CATEGORY_LLM, CredentialSecret, CredentialStore, PROVIDER_ANTHROPIC};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::{
    Event as TracingEvent, Subscriber,
    field::{Field, Visit},
    instrument::WithSubscriber as _,
};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt as _},
    registry,
};
use uuid::Uuid;

use super::{
    Error,
    cassette::{self, Framed, Recorded},
    inspect, model_details, options,
    schema::agent_method,
    served_models,
    transcript::PreparedRequest,
    transport::{self, NativeArtifact, Transport},
};
use crate::{
    error::{StreamError, StreamErrorKind},
    event::{Event, EventPart, FinishReason},
    query::{ChatQuery, QueryContext},
};

/// Return the Claude Code login directory to use when recording fixtures.
///
/// Picks the lexicographically first subscription profile registered via `jp
/// provider llm auth login anthropic`.
/// Returns `None` if no subscription profile is registered, falling back to
/// Claude Code's default login.
pub(super) fn recording_login() -> Option<Utf8PathBuf> {
    let document = CredentialStore::file_default().ok()?.load().ok()?;
    document
        .profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC)?
        .iter()
        .filter_map(|(name, credential)| match &credential.secret {
            CredentialSecret::External { directory } => Some((name, directory)),
            _ => None,
        })
        .min_by_key(|(name, _)| *name)
        .map(|(_, directory)| directory.clone())
}

/// Test-only observer of the production diagnostic event, never conversation
/// metadata.
#[derive(Clone, Default)]
pub(super) struct UsageCapture(Arc<Mutex<Option<Value>>>);

impl UsageCapture {
    pub(super) fn snapshot(&self) -> Option<Value> {
        self.0.lock().unwrap().clone()
    }
}

struct UsageVisitor(Option<Value>);
impl Visit for UsageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "usage" {
            self.0 = Some(
                serde_json::from_str(&format!("{value:?}")).expect("usage diagnostic must be JSON"),
            );
        }
    }
}

impl<S: Subscriber> Layer<S> for UsageCapture {
    fn on_event(&self, event: &TracingEvent<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "jp_llm::provider::anthropic::acp::transport" {
            return;
        }
        let mut visitor = UsageVisitor(None);
        event.record(&mut visitor);
        if let Some(value) = visitor.0 {
            *self.0.lock().unwrap() = Some(value);
        }
    }
}

fn query(policy: CachePolicy, tag: &str) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = "anthropic/claude-opus-5".parse().unwrap();
    config.assistant.model.parameters.max_tokens = Some(128);
    config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
    config.assistant.request.cache = policy;
    let timestamp = datetime!(2026-09-11 12:00:00 Z);
    let mut events = ConversationStream::new(config.into()).with_created_at(timestamp);
    events.extend([
        ConversationEvent::new(
            ChatRequest::from("The active invoice is INV-1042."),
            timestamp,
        ),
        ConversationEvent::new(ChatResponse::message("Acknowledged."), timestamp),
        ConversationEvent::new(
            ChatRequest::from("Return only the active invoice ID."),
            timestamp,
        ),
    ]);
    // A stable prefix long enough for the model to cache it, and no longer:
    // the recording holds one copy per connection, so every line here costs
    // three in a committed file. Recording with 2000 lines produced 40920
    // cacheable tokens, far past any minimum.
    //
    // A prefix that stopped qualifying would fail the next recording rather
    // than pass quietly, since the first conversation asserts the cache entry
    // was created.
    let reference = "Invoice INV-1042: amount 125, status paid.\n".repeat(400);
    ThreadBuilder::new()
        .with_system_prompt(format!(
            "Qualification {tag}. Use the supplied invoice history.\n{reference}"
        ))
        .with_events(events)
        .build()
        .unwrap()
        .into()
}

pub(super) fn context() -> QueryContext {
    QueryContext {
        root: Utf8PathBuf::from_path_buf(env::current_dir().unwrap()).unwrap(),
        mcp_endpoint: None,
        invocation: None,
    }
}

/// Mode-specific inputs to `transport::drive` (live vs. replayed).
struct Connection {
    artifact: NativeArtifact,
    environment: BTreeMap<String, String>,
    transport: Box<dyn Transport>,
}

/// Run one conversation and return the usage the runtime reported.
async fn conversation(
    policy: CachePolicy,
    tag: &str,
    prepare: impl FnOnce(&PreparedRequest) -> Connection,
) -> Value {
    let model = model_details(&"claude-opus-5".parse().unwrap());
    let prepared = PreparedRequest::new(&model, query(policy, tag)).unwrap();
    let connection = prepare(&prepared);

    let (response, usage) = exchange(prepared, connection).await;
    assert_eq!(response.trim(), "INV-1042");
    usage
}

/// Send `prepared` over `connection`, and return the response text and the
/// usage the runtime reported, once the request completes.
async fn exchange(prepared: PreparedRequest, connection: Connection) -> (String, Value) {
    let Connection {
        artifact,
        environment,
        transport,
    } = connection;

    let capture = UsageCapture::default();
    let subscriber = registry().with(capture.clone());
    let (sender, mut receiver) = mpsc::channel(64);
    let driver = transport::drive(
        prepared,
        context(),
        vec![],
        environment,
        artifact,
        transport,
        sender,
    )
    .with_subscriber(subscriber);

    let collect = async {
        let mut finish = None;
        let mut response = String::new();
        while let Some(event) = receiver.recv().await {
            match event.unwrap() {
                Event::Part {
                    part: EventPart::Message(text),
                    ..
                } => response.push_str(&text),
                Event::Finished(reason) => finish = Some(reason),
                _ => {}
            }
        }
        (finish, response)
    };

    let (result, (finish, response)) = tokio::time::timeout(Duration::from_mins(2), async {
        tokio::join!(driver, collect)
    })
    .await
    .expect("the ACP conversation exceeded two minutes");

    result.unwrap();
    assert_eq!(finish, Some(FinishReason::Completed));
    (
        response,
        capture.snapshot().expect("runtime did not report usage"),
    )
}

/// Reach the installed adapter under `login`, writing the transcript it resumes
/// from and recording every message it exchanges into `fixture`.
fn live(
    fixture: &'static str,
    policy: CachePolicy,
    login: Option<Utf8PathBuf>,
) -> impl FnOnce(&PreparedRequest) -> Connection {
    move |prepared| {
        let launch = transport::launch(prepared, &context(), policy, login.as_deref())
            .expect("a prepared launch");
        Connection {
            artifact: launch.artifact,
            // `launch` populates the storage environment variables for `login`
            // so the session options match a production request.
            environment: launch.environment,
            transport: Box::new(transport::Spawned {
                command: launch.command,
                tap: cassette::tap(fixture),
            }),
        }
    }
}

/// The session the recording resumed, when it resumed one.
///
/// Read back out of the `session/load` JP sent, which is the only place the id
/// appears before the agent starts answering.
fn recorded_session(script: &[Framed]) -> Option<Uuid> {
    script
        .iter()
        .find(|entry| entry.message["method"] == json!(agent_method::SESSION_LOAD))
        .and_then(|entry| entry.message["params"]["sessionId"].as_str())
        .and_then(|id| id.parse().ok())
}

/// Answer from one recorded connection, touching neither the network nor the
/// Claude directory.
///
/// The transcript is not written, because nothing here reads one.
/// The session id is the recording's own: JP drops every SDK notification whose
/// session is not the one it opened, so a replay that minted a fresh id would
/// decode an empty conversation and report the result as missing.
///
/// A recording with no `session/load` had no history to resume, and leaving the
/// id unset is what makes the replay open with `session/new` as it did.
fn replayed(
    script: Vec<Framed>,
    policy: CachePolicy,
) -> impl FnOnce(&PreparedRequest) -> Connection {
    move |prepared| Connection {
        artifact: NativeArtifact::resume(recorded_session(&script)),
        environment: options::environment(prepared, policy),
        transport: Box::new(Recorded(script)),
    }
}

/// The usage without its session id, which a live run mints per connection and
/// a replay adopts from the recording, so it differs between them without
/// saying anything about either.
fn anonymous(usage: &Value) -> Value {
    let mut usage = usage.clone();
    if let Some(object) = usage.as_object_mut() {
        object.insert("native_session_id".into(), json!("[session]"));
    }
    usage
}

/// What keeps one run's cache measurements out of the next run's way.
///
/// A recording needs a tag nothing has seen, so its first conversation meets a
/// cold cache and the entry it creates is its own; all three share it, so the
/// second meets what the first left.
/// Generated rather than asked for, since "fresh every time" is a property a
/// machine keeps and a person forgets.
///
/// A replay measures no cache, so it takes a fixed tag and stays reproducible.
fn tag(recording: bool) -> String {
    if recording {
        Uuid::new_v4().to_string()
    } else {
        "replay".to_owned()
    }
}

/// Run one conversation against `script` in replay mode, or against the live
/// runtime under `login` when recording.
async fn attempt(
    policy: CachePolicy,
    tag: &str,
    script: Option<Vec<Framed>>,
    login: Option<&Utf8Path>,
) -> Value {
    match script {
        Some(script) => conversation(policy, tag, replayed(script, policy)).await,
        None => {
            conversation(
                policy,
                tag,
                live("live", policy, login.map(Utf8Path::to_owned)),
            )
            .await
        }
    }
}

fn tokens(snapshot: &Value, key: &str) -> u64 {
    let requests = snapshot["requests"]
        .as_object()
        .expect("missing main request usage");
    assert!(!requests.is_empty(), "runtime omitted main request usage");
    requests
        .values()
        .map(|usage| {
            usage[key]
                .as_u64()
                .expect("runtime omitted a token counter")
        })
        .sum()
}

/// Three conversations: a cached one, the same one again, and one with caching
/// off.
///
/// Replayed by default, so this costs nothing and proves the recorded traffic
/// still decodes into the events and usage JP reports.
/// Under `RECORD=1` it reaches the runtime instead, and adds the measurements
/// only a live service can answer: that an entry was created, that a second
/// session reconstructed it, and that turning caching off stops both.
/// Those cannot be replayed: a fixture compared against itself passes whatever
/// it contains.
#[tokio::test]
async fn cache_reconstruction() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        // Reaching the runtime with a stale adapter or a lapsed login produces
        // a failure that reads as a protocol problem, so check first.
        inspect(login.as_deref())
            .await
            .expect("a qualified adapter and an active login");
    }
    let tag = tag(recording);

    let mut scripts = if recording {
        Vec::new()
    } else {
        let read = cassette::read("live").unwrap_or_else(|error| panic!("{error}"));
        let scripts = cassette::connections(read);
        assert_eq!(
            scripts.len(),
            3,
            "the recording should hold one connection per request"
        );
        scripts
    }
    .into_iter();

    let login = login.as_deref();
    let first = attempt(CachePolicy::Short, &tag, scripts.next(), login).await;
    let repeat = attempt(CachePolicy::Short, &tag, scripts.next(), login).await;
    let off = attempt(CachePolicy::Off, &tag, scripts.next(), login).await;

    insta::assert_json_snapshot!(
        "cache_reconstruction_usage",
        json!({
            "initial": anonymous(&first),
            "reconstructed": anonymous(&repeat),
            "off": anonymous(&off),
        })
    );

    if !recording {
        return;
    }

    println!("{}", json!({"case": "initial", "usage": first}));
    println!("{}", json!({"case": "reconstructed", "usage": repeat}));
    println!("{}", json!({"case": "off", "usage": off}));
    assert!(
        tokens(&first, "cache_creation_input_tokens") > 0,
        "runtime-managed caching did not create an entry"
    );
    assert_ne!(first["native_session_id"], repeat["native_session_id"]);
    assert!(
        tokens(&repeat, "cache_read_input_tokens") > 0,
        "reconstruction did not reuse any cache"
    );
    assert_eq!(tokens(&off, "cache_read_input_tokens"), 0);
    assert_eq!(tokens(&off, "cache_creation_input_tokens"), 0);
}

const READ_NOTES: &str = "Read the notes.";
const ASK_INVOICE: &str = "What is the active invoice ID? Answer with the ID only.";
const ASK_AGAIN: &str = "Repeat the ID.";

/// A conversation on Sonnet 5.5 with notes attached, whose requests are
/// `requests` in order, with `answers` after all but the last.
fn notes_query(tag: &str, requests: &[&str], answers: &[&str]) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = "anthropic/claude-sonnet-5-5".parse().unwrap();
    config.assistant.model.parameters.max_tokens = Some(64);
    config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
    config.assistant.request.cache = CachePolicy::Short;
    let timestamp = datetime!(2026-09-11 12:00:00 Z);
    let mut events = ConversationStream::new(config.into()).with_created_at(timestamp);
    for (index, request) in requests.iter().enumerate() {
        events.extend([ConversationEvent::new(
            ChatRequest::from(*request),
            timestamp,
        )]);
        if let Some(answer) = answers.get(index) {
            events.extend([ConversationEvent::new(
                ChatResponse::message(*answer),
                timestamp,
            )]);
        }
    }
    ThreadBuilder::new()
        .with_system_prompt(format!(
            "Qualification {tag}. Answer from the attached notes."
        ))
        .with_attachments(vec![Attachment::text(
            "file:///notes.md",
            "The active invoice is INV-1042.",
        )])
        .with_events(events)
        .build()
        .unwrap()
        .into()
}

/// Two turns of one conversation, each in its own connection, as every ACP
/// request is.
///
/// The second turn resumes from the transcript JP writes, so under `RECORD=1`
/// its first request must read everything the first turn's request cached: the
/// attached notes, the reply Claude Code inserted after them, and the context
/// records JP writes after the first prompt.
/// The first turn already has an exchange in its history, so its request ends
/// on a user prompt rather than on Claude Code's `# Environment` system
/// message, whose cache entry the API does not read back on the next turn
/// (anthropics/anthropic-sdk-python#2080).
///
/// Replayed, it proves the recorded traffic still decodes; the cache comparison
/// only means something live.
#[tokio::test]
async fn a_follow_up_turn_reads_the_previous_turn_from_cache() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect(login.as_deref())
            .await
            .expect("a qualified adapter and an active login");
    }
    let tag = tag(recording);

    let mut scripts = if recording {
        Vec::new()
    } else {
        let read = cassette::read("cross_turn").unwrap_or_else(|error| panic!("{error}"));
        let scripts = cassette::connections(read);
        assert_eq!(
            scripts.len(),
            2,
            "the recording should hold one connection per turn"
        );
        scripts
    }
    .into_iter();
    let connect = |prepared: &PreparedRequest, script: Option<Vec<Framed>>| match script {
        Some(script) => replayed(script, CachePolicy::Short)(prepared),
        None => live("cross_turn", CachePolicy::Short, login.clone())(prepared),
    };
    let model = model_details(&"claude-sonnet-5-5".parse().unwrap());

    let first = PreparedRequest::new(
        &model,
        notes_query(&tag, &[READ_NOTES, ASK_INVOICE], &["Done."]),
    )
    .unwrap();
    let connection = connect(&first, scripts.next());
    let (answer, first_usage) = exchange(first, connection).await;
    assert_eq!(answer.trim(), "INV-1042");

    let second = PreparedRequest::new(
        &model,
        notes_query(&tag, &[READ_NOTES, ASK_INVOICE, ASK_AGAIN], &[
            "Done.",
            answer.trim(),
        ]),
    )
    .unwrap();
    let connection = connect(&second, scripts.next());
    let (_, second_usage) = exchange(second, connection).await;

    if !recording {
        return;
    }

    println!("{}", json!({"turn": 1, "usage": first_usage}));
    println!("{}", json!({"turn": 2, "usage": second_usage}));
    let cached = tokens(&first_usage, "cache_read_input_tokens")
        + tokens(&first_usage, "cache_creation_input_tokens");
    let read = tokens(&second_usage, "cache_read_input_tokens");
    assert!(
        read >= cached,
        "the follow-up turn read {read} cached tokens; the turn before it cached {cached}"
    );
}

pub(super) fn only_connection(name: &str) -> Vec<Framed> {
    let read = cassette::read(name).unwrap_or_else(|error| panic!("{error}"));
    let mut scripts = cassette::connections(read);
    assert_eq!(scripts.len(), 1, "`{name}` should hold one connection");
    scripts.remove(0)
}

/// Under `RECORD=1`, opens a session against the installed adapter without
/// sending a prompt, so recording consumes no subscription quota.
#[tokio::test]
async fn listed_models() {
    let listed = if cassette::recording() {
        let login = recording_login();
        inspect(login.as_deref())
            .await
            .expect("a qualified adapter and an active login");
        transport::list_models(login.as_deref()).await.unwrap()
    } else {
        let script = only_connection("models");
        transport::models(Box::new(Recorded(script)), Utf8Path::new("/tmp"))
            .await
            .unwrap()
    };

    let models = served_models(&listed);
    assert!(
        models.len() > 1,
        "the adapter should offer more than one model, got: {models:?}"
    );
    insta::assert_json_snapshot!(
        "listed_models",
        models
            .iter()
            .map(|model| json!({"id": model.id.to_string(), "display_name": model.display_name}))
            .collect::<Vec<_>>()
    );
}

fn short_query(model: &str) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = format!("anthropic/{model}").parse().unwrap();
    config.assistant.model.parameters.max_tokens = Some(16);
    config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
    config.assistant.request.cache = CachePolicy::Off;
    let timestamp = datetime!(2026-09-11 12:00:00 Z);
    let mut events = ConversationStream::new(config.into()).with_created_at(timestamp);
    events.extend([ConversationEvent::new(
        ChatRequest::from("Reply with OK."),
        timestamp,
    )]);
    ThreadBuilder::new()
        .with_events(events)
        .build()
        .unwrap()
        .into()
}

#[tokio::test]
async fn unknown_model_is_refused_as_unknown() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect(login.as_deref())
            .await
            .expect("a qualified adapter and an active login");
    }

    let model = model_details(&"foobarbaz".parse().unwrap());
    let prepared = PreparedRequest::new(&model, short_query("foobarbaz")).unwrap();
    let Connection {
        artifact,
        environment,
        transport,
    } = if recording {
        live("unknown_model", CachePolicy::Off, login)(&prepared)
    } else {
        replayed(only_connection("unknown_model"), CachePolicy::Off)(&prepared)
    };

    let (sender, mut receiver) = mpsc::channel(64);
    let driver = transport::drive(
        prepared,
        context(),
        vec![],
        environment,
        artifact,
        transport,
        sender,
    );
    let drain = async { while receiver.recv().await.is_some() {} };

    let (result, ()) = tokio::time::timeout(Duration::from_mins(2), async {
        tokio::join!(driver, drain)
    })
    .await
    .expect("the ACP conversation exceeded two minutes");

    let error = match result {
        Ok(()) => panic!("Claude Code answered for `foobarbaz` instead of refusing it"),
        Err(Error::Stream(error)) => *error,
        Err(error) => StreamError::other(error.to_string()),
    };
    assert_eq!(
        error.kind,
        StreamErrorKind::UnknownModel,
        "refused as {:?}: {}",
        error.kind,
        error.message()
    );
}
