//! The subscription conversation, recorded once and replayed thereafter.
//!
//! Without `RECORD`, these replay `tests/fixtures/acp/live.jsonl`: no adapter
//! is spawned, no allowance is spent, and a missing recording fails rather than
//! passing quietly.
//! With `RECORD=1` they reach the installed runtime, measure what its caching
//! actually does, and write the recording back.
//! Same switch and same fixture root as the workspace's HTTP cassettes.
//!
//! The recording is the only non-circular evidence that [`schema`] spells the
//! protocol's field names correctly: those types are written by hand, and a
//! fixture written from the same reading of the spec would agree with them
//! whether or not the adapter does.
//!
//! `live.jsonl` does not cover a tool host, so it has no
//! `session/request_permission` requests or tool-call session updates.
//! Capturing those requires a recording with tools enabled: `cut_off_tests`
//! records against a stub tool server, and `RECORD=1 jp query` records against
//! the JP MCP Host.
//!
//! [`schema`]: crate::provider::anthropic::acp::schema

use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use datetime_literal::datetime;
use jp_config::{
    AppConfig,
    assistant::request::CachePolicy,
    model::{id::ModelIdOrAliasConfig, parameters::ReasoningConfig},
};
use jp_content::Resource;
use jp_conversation::{
    ConversationStream, EventKind,
    event::{ChatRequest, ChatResponse, ConversationEvent},
    thread::ThreadBuilder,
};
use jp_test::fixtures_dir;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::{layer::SubscriberExt as _, registry};
use uuid::Uuid;

use crate::{
    error::{StreamError, StreamErrorKind},
    event::{Event, EventPart, FinishReason},
    provider::anthropic::acp::{
        Error,
        cassette::{
            self, Framed,
            tests::test_support::{self as replay, Recorded, recorded_session},
        },
        model_details, options, served_models,
        tests::test_support::{
            UsageCapture, context, inspect_qualified, only_connection, recording_login,
        },
        transcript::PreparedRequest,
        transport::{self, Connection, NativeArtifact},
        usage::UNREAD_BOUNDARY_TOKENS,
    },
    query::ChatQuery,
    tests::test_support::assert_no_private_paths,
};

fn query(policy: CachePolicy, tag: &str) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = "anthropic/claude-opus-5"
        .parse::<ModelIdOrAliasConfig>()
        .unwrap()
        .into();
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

/// Send `prepared` over `connection` and return the completed response text and
/// runtime usage.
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
/// In replay mode, extracts the tag from the recorded system prompt so the
/// replayed request matches.
fn tag(scripts: &[Vec<Framed>]) -> String {
    let Some(script) = scripts.first() else {
        return Uuid::new_v4().to_string();
    };

    script
        .iter()
        .find_map(|frame| {
            frame
                .message
                .pointer("/params/_meta/claudeCode/options/systemPrompt/prompt")?
                .as_str()?
                .strip_prefix("Qualification ")?
                .split_once('.')
                .map(|(tag, _)| tag.to_owned())
        })
        .expect("the recording's system prompt names its tag")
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
        inspect_qualified(login.as_deref()).await;
    }
    let scripts = if recording {
        Vec::new()
    } else {
        let read = replay::read("live").unwrap_or_else(|error| panic!("{error}"));
        let scripts = replay::connections(read);
        assert_eq!(
            scripts.len(),
            3,
            "the recording should hold one connection per request"
        );
        scripts
    };
    let tag = tag(&scripts);
    let mut scripts = scripts.into_iter();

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
    assert_no_private_paths(&fixtures_dir().join("acp"), "live");
}

const ASK_INVOICE: &str = "What is the active invoice ID? Answer with the ID only.";
const ASK_AGAIN: &str = "Repeat the ID.";
const NOTES: &str = "The active invoice is INV-1042.";

/// Build a Sonnet 5.5 query that interleaves `requests` and `answers`, with
/// `notes` attached to the request at index `attached`.
fn notes_query(
    tag: &str,
    attached: usize,
    notes: &str,
    requests: &[&str],
    answers: &[&str],
) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = "anthropic/claude-sonnet-5-5"
        .parse::<ModelIdOrAliasConfig>()
        .unwrap()
        .into();
    config.assistant.model.parameters.max_tokens = Some(64);
    config.assistant.model.parameters.reasoning = Some(ReasoningConfig::Off);
    config.assistant.request.cache = CachePolicy::Short;
    let timestamp = datetime!(2026-09-11 12:00:00 Z);
    let mut events = ConversationStream::new(config.into()).with_created_at(timestamp);
    for (index, request) in requests.iter().enumerate() {
        let mut request = ChatRequest::from(*request);
        if index == attached {
            request.attach(
                "file:///notes.md",
                Resource::text("file:///notes.md", notes),
            );
        }
        events.extend([ConversationEvent::new(request, timestamp)]);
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
/// The first turn is a single request, so with Claude Code 2.1.355 its last
/// cache breakpoint sits on the `# Environment` system message sent after the
/// first prompt.
/// This test measures the cache read, not the request layout.
/// If a runtime update moves `# Environment`, the test still passes without
/// covering a request that ends with a system message.
/// See W-00dxybe#context-switches for how to verify the request layout.
///
/// In replay mode, this test verifies that the recorded traffic still decodes
/// and that each turn makes one request.
/// The cache comparison runs only in live `RECORD=1` mode.
#[tokio::test]
async fn a_follow_up_turn_reads_the_previous_turn_from_cache() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect_qualified(login.as_deref()).await;
    }
    let scripts = if recording {
        Vec::new()
    } else {
        let read = replay::read("cross_turn").unwrap_or_else(|error| panic!("{error}"));
        let scripts = replay::connections(read);
        assert_eq!(
            scripts.len(),
            2,
            "the recording should hold one connection per turn"
        );
        scripts
    };
    let tag = tag(&scripts);
    let mut scripts = scripts.into_iter();
    let connect = |prepared: &PreparedRequest, script: Option<Vec<Framed>>| match script {
        Some(script) => replayed(script, CachePolicy::Short)(prepared),
        None => live("cross_turn", CachePolicy::Short, login.clone())(prepared),
    };
    let model = model_details(&"claude-sonnet-5-5".parse().unwrap());

    let first =
        PreparedRequest::new(&model, notes_query(&tag, 0, NOTES, &[ASK_INVOICE], &[])).unwrap();
    let connection = connect(&first, scripts.next());
    let (answer, first_usage) = exchange(first, connection).await;
    assert_eq!(answer.trim(), "INV-1042");

    let second = PreparedRequest::new(
        &model,
        notes_query(&tag, 0, NOTES, &[ASK_INVOICE, ASK_AGAIN], &[answer.trim()]),
    )
    .unwrap();
    let connection = connect(&second, scripts.next());
    let (_, second_usage) = exchange(second, connection).await;

    // A second request in a turn would add its reads and writes to the sums
    // compared below.
    for (turn, usage) in [(1, &first_usage), (2, &second_usage)] {
        assert_eq!(
            usage["requests"].as_object().map(serde_json::Map::len),
            Some(1),
            "turn {turn} should make one request: {usage}"
        );
    }

    if !recording {
        return;
    }

    println!("{}", json!({"turn": 1, "usage": first_usage}));
    println!("{}", json!({"turn": 2, "usage": second_usage}));
    let cached = tokens(&first_usage, "cache_read_input_tokens")
        + tokens(&first_usage, "cache_creation_input_tokens");
    let read = tokens(&second_usage, "cache_read_input_tokens");
    assert!(
        cached > 0,
        "the first turn cached nothing, so the comparison proves no reuse"
    );
    assert!(
        read + UNREAD_BOUNDARY_TOKENS >= cached,
        "the follow-up turn read {read} cached tokens; the turn before it cached {cached}"
    );
}

const ASK_READY: &str = "Reply with the word ready, and nothing else.";
const ASK_AMOUNT: &str = "What is the amount of that invoice? Answer with the number only.";
const INVOICE_NOTES: &str = "The active invoice is INV-1042. Its amount is 125.";

/// Three turns of one conversation, with the notes attached on the second.
///
/// The second turn sends the notes with the prompt it asks, after a first
/// prompt that attached nothing.
/// The third resumes from the transcript JP writes, in which the notes sit with
/// the second prompt, and asks for a fact no earlier answer stated.
/// Claude Code has to read the document in both positions for the two answers
/// to come out right.
#[tokio::test]
async fn a_resource_attached_on_a_later_prompt_reaches_the_model() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect_qualified(login.as_deref()).await;
    }
    let scripts = if recording {
        Vec::new()
    } else {
        let read = replay::read("later_attachment").unwrap_or_else(|error| panic!("{error}"));
        let scripts = replay::connections(read);
        assert_eq!(
            scripts.len(),
            3,
            "the recording should hold one connection per turn"
        );
        scripts
    };
    let tag = tag(&scripts);
    let mut scripts = scripts.into_iter();
    let connect = |prepared: &PreparedRequest, script: Option<Vec<Framed>>| match script {
        Some(script) => replayed(script, CachePolicy::Short)(prepared),
        None => live("later_attachment", CachePolicy::Short, login.clone())(prepared),
    };
    let model = model_details(&"claude-sonnet-5-5".parse().unwrap());
    let query = |requests: &[&str], answers: &[&str]| {
        PreparedRequest::new(
            &model,
            notes_query(&tag, 1, INVOICE_NOTES, requests, answers),
        )
        .unwrap()
    };

    let first = query(&[ASK_READY], &[]);
    let connection = connect(&first, scripts.next());
    let (ready, _) = exchange(first, connection).await;

    let second = query(&[ASK_READY, ASK_INVOICE], &[ready.trim()]);
    let connection = connect(&second, scripts.next());
    let (invoice, _) = exchange(second, connection).await;
    assert_eq!(invoice.trim(), "INV-1042");

    let third = query(&[ASK_READY, ASK_INVOICE, ASK_AMOUNT], &[
        ready.trim(),
        invoice.trim(),
    ]);
    let connection = connect(&third, scripts.next());
    let (amount, _) = exchange(third, connection).await;
    assert_eq!(amount.trim(), "125");

    if recording {
        assert_no_private_paths(&fixtures_dir().join("acp"), "later_attachment");
    }
}

/// Under `RECORD=1`, opens a session against the installed adapter without
/// sending a prompt, so recording consumes no subscription quota.
#[tokio::test]
async fn listed_models() {
    let listed = if cassette::recording() {
        let login = recording_login();
        inspect_qualified(login.as_deref()).await;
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

fn short_query(model: &str, max_tokens: u32) -> ChatQuery {
    let mut config = AppConfig::new_test();
    config.assistant.model.id = format!("anthropic/{model}")
        .parse::<ModelIdOrAliasConfig>()
        .unwrap()
        .into();
    config.assistant.model.parameters.max_tokens = Some(max_tokens);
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
        inspect_qualified(login.as_deref()).await;
    }

    let model = model_details(&"foobarbaz".parse().unwrap());
    let prepared = PreparedRequest::new(&model, short_query("foobarbaz", 16)).unwrap();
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

    if recording {
        assert_no_private_paths(&fixtures_dir().join("acp"), "unknown_model");
    }
}

/// Uses an unsatisfiable recursive schema (every object requires another nested
/// object), which Anthropic documents for triggering
/// `schema_enforcement_failed`.
///
/// Claude Code validates structured output via its `StructuredOutput` tool
/// rather than sending the schema as an API output format.
/// After exhausting its retries, it ends the turn as a success with no
/// structured output, which JP reports as an error.
#[tokio::test]
async fn an_unmatchable_schema_fails_the_request() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect_qualified(login.as_deref()).await;
    }

    let mut query = short_query("claude-sonnet-5-6", 1024);
    let Some(ConversationEvent {
        kind: EventKind::ChatRequest(request),
        ..
    }) = query.thread.events.iter_mut().next_back()
    else {
        panic!("expected the pending request")
    };
    request.schema = Some(
        serde_json::from_value(json!({
            "type": "object",
            "properties": {"next": {"$ref": "#"}},
            "required": ["next"],
            "additionalProperties": false,
        }))
        .unwrap(),
    );

    let model = model_details(&"claude-sonnet-5-6".parse().unwrap());
    let prepared = PreparedRequest::new(&model, query).unwrap();
    let Connection {
        artifact,
        environment,
        transport,
    } = if recording {
        live("unmatchable_schema", CachePolicy::Off, login)(&prepared)
    } else {
        replayed(only_connection("unmatchable_schema"), CachePolicy::Off)(&prepared)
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
    let finish = async {
        let mut finish = None;
        while let Some(event) = receiver.recv().await {
            if let Ok(Event::Finished(reason)) = event {
                finish = Some(reason);
            }
        }
        finish
    };

    let (result, finish) = tokio::time::timeout(Duration::from_mins(2), async {
        tokio::join!(driver, finish)
    })
    .await
    .expect("the ACP conversation exceeded two minutes");

    let Err(Error::Stream(error)) = result else {
        panic!("expected a stream error, got {result:?}")
    };
    assert_eq!(error.message(), "Claude Code returned no structured output");
    assert_eq!(error.kind, StreamErrorKind::UnusableResponse {
        retryable: false
    });
    assert_eq!(finish, None);

    if recording {
        assert_no_private_paths(&fixtures_dir().join("acp"), "unmatchable_schema");
    }
}

/// Claude Code offers the newest model of a family under the family alias,
/// labeled with its version (`sonnet`, labeled `Sonnet 5.6`).
/// A request for `claude-sonnet-5-6` must select that offer and be answered by
/// that model, not by another model of the family.
#[tokio::test]
async fn a_family_alias_serves_its_labeled_version() {
    let recording = cassette::recording();
    let login = recording.then(recording_login).flatten();
    if recording {
        inspect_qualified(login.as_deref()).await;
    }

    // The model always thinks, and thinking counts toward the output limit.
    let model = model_details(&"claude-sonnet-5-6".parse().unwrap());
    let prepared = PreparedRequest::new(&model, short_query("claude-sonnet-5-6", 1024)).unwrap();
    let connection = if recording {
        live("family_alias", CachePolicy::Off, login)(&prepared)
    } else {
        replayed(only_connection("family_alias"), CachePolicy::Off)(&prepared)
    };

    let (response, usage) = exchange(prepared, connection).await;

    assert_eq!(response.trim().trim_end_matches('.'), "OK");
    let answered_by = usage["requests"]
        .as_object()
        .expect("the runtime reported its requests")
        .values()
        .map(|request| request["model"].clone())
        .collect::<Vec<_>>();
    assert_eq!(answered_by, [json!("claude-sonnet-5-6")]);

    if recording {
        assert_no_private_paths(&fixtures_dir().join("acp"), "family_alias");
    }
}
