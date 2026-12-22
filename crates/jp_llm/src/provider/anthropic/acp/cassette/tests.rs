//! Tests for the cassette machinery itself.
//!
//! Every script here is written by hand, so none of it is evidence about the
//! adapter's wire format.
//! What it covers is the replay harness: that a recorded conversation reaches
//! JP in the right order, that an answer finds the request it belongs to, and
//! that a script which stops agreeing with JP says so.

use std::time::Duration;

use serde_json::json;
use test_support::{Recorded, check_versions, connections, parse, read, tool_results};
use tokio::time::timeout;

use super::*;
use crate::provider::anthropic::acp::{
    ADAPTER_VERSION, CLAUDE_VERSION,
    rpc::{Handler, Inbound, Request, RpcError, drive},
    transport::{Foreground, Transport as _},
};

#[path = "test_support.rs"]
pub(crate) mod test_support;

/// A request with no parameters, standing in for whatever JP sends first.
#[derive(Serialize)]
struct Ping;

impl Request for Ping {
    const METHOD: &'static str = "ping";

    type Response = Value;
}

/// A second method, for proving a divergence is reported against the right one.
#[derive(Serialize)]
struct Pong;

impl Request for Pong {
    const METHOD: &'static str = "pong";

    type Response = Value;
}

/// A `session/new` carrying whatever parameters a test gives it.
#[derive(Serialize)]
#[serde(transparent)]
struct NewSession(Value);

impl Request for NewSession {
    const METHOD: &'static str = "session/new";

    type Response = Value;
}

/// A foreground that sends one `session/new` with `params`.
fn new_session(params: Value) -> Foreground {
    Box::new(move |peer| {
        Box::pin(async move {
            peer.request(NewSession(params)).await?;
            Ok(())
        })
    })
}

/// A recording of one `session/new` with `params`, and its answer.
fn new_session_script(params: &Value) -> Vec<Framed> {
    vec![
        jp(json!({"jsonrpc": "2.0", "id": 7, "method": "session/new", "params": params})),
        agent(json!({"jsonrpc": "2.0", "id": 7, "result": {}})),
    ]
}

fn jp(message: Value) -> Framed {
    Framed {
        connection: 0,
        from: Side::Jp,
        message,
    }
}

fn agent(message: Value) -> Framed {
    Framed {
        connection: 0,
        from: Side::Agent,
        message,
    }
}

/// A handler that answers every agent request with `answer` and accepts every
/// notification, recording what it saw.
fn handler(answer: Value, seen: Arc<Mutex<Vec<String>>>) -> Handler {
    Box::new(move |inbound| {
        let answer = answer.clone();
        let seen = seen.clone();
        Box::pin(async move {
            let method = match inbound {
                Inbound::Notification { method, .. } | Inbound::Request { method, .. } => method,
            };
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(method);
            Ok(answer)
        })
    })
}

/// A foreground that sends one `Ping` and keeps the answer.
fn ping_into(slot: Arc<Mutex<Option<Value>>>) -> Foreground {
    Box::new(move |peer| {
        Box::pin(async move {
            let answer = peer.request(Ping).await?;
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            Ok(())
        })
    })
}

/// Run `script` against a foreground sequence, returning its outcome.
async fn against(
    script: Vec<Framed>,
    foreground: Foreground,
) -> (Result<(), RpcError>, Vec<String>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let transport = Box::new(Recorded(script));
    let outcome = timeout(
        Duration::from_secs(5),
        transport.connect(handler(Value::Null, seen.clone()), foreground),
    )
    .await
    .expect("the replayed connection did not settle");
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner).clone();
    (outcome, seen)
}

#[tokio::test]
async fn a_recorded_answer_reaches_the_request_it_belongs_to() {
    let script = vec![
        jp(json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": null})),
        agent(json!({"jsonrpc": "2.0", "id": 1, "result": {"pong": true}})),
    ];
    let answered = Arc::new(Mutex::new(None));
    let captured = answered.clone();
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            let response = peer.request(Ping).await?;
            *captured.lock().unwrap_or_else(PoisonError::into_inner) = Some(response);
            Ok(())
        })
    });

    let (outcome, _) = against(script, foreground).await;

    outcome.unwrap();
    assert_eq!(
        answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
        Some(json!({"pong": true}))
    );
}

/// A recording made in one run carries that run's ids, and a replay allocates
/// its own from one.
/// An answer keyed on the recorded id would never be delivered.
#[tokio::test]
async fn an_answer_recorded_under_another_id_is_still_delivered() {
    let script = vec![
        jp(json!({"jsonrpc": "2.0", "id": 74, "method": "ping", "params": null})),
        agent(json!({"jsonrpc": "2.0", "id": 74, "result": {"pong": true}})),
    ];
    let answered = Arc::new(Mutex::new(None));
    let captured = answered.clone();
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            let response = peer.request(Ping).await?;
            *captured.lock().unwrap_or_else(PoisonError::into_inner) = Some(response);
            Ok(())
        })
    });

    let (outcome, _) = against(script, foreground).await;

    outcome.unwrap();
    assert_eq!(
        answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
        Some(json!({"pong": true}))
    );
}

/// The shape a permission prompt takes: the agent interrupts with a request of
/// its own while JP's is still open, and JP's answer comes before the result.
#[tokio::test]
async fn an_agent_request_is_served_while_jps_own_is_outstanding() {
    let script = vec![
        jp(json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": null})),
        agent(json!({"jsonrpc": "2.0", "method": "notice", "params": {}})),
        agent(json!({"jsonrpc": "2.0", "id": 900, "method": "permission", "params": {}})),
        jp(json!({"jsonrpc": "2.0", "id": 900, "result": null})),
        agent(json!({"jsonrpc": "2.0", "id": 1, "result": {"pong": true}})),
    ];
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            peer.request(Ping).await?;
            Ok(())
        })
    });

    let (outcome, seen) = against(script, foreground).await;

    outcome.unwrap();
    assert_eq!(seen, vec!["notice".to_owned(), "permission".to_owned()]);
}

#[tokio::test]
async fn a_script_that_expects_another_method_reports_both() {
    let script = vec![jp(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))];
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            peer.request(Pong).await?;
            Ok(())
        })
    });

    let (outcome, _) = against(script, foreground).await;

    assert_eq!(
        outcome.unwrap_err().message,
        "the recording has `ping` where JP sent `pong`"
    );
}

/// The same method with different parameters is a different request: a replay
/// that only compared methods would answer a prompt JP never recorded.
#[tokio::test]
async fn a_request_with_other_params_reports_where_it_differs() {
    let script = new_session_script(&json!({"_meta": {"systemPrompt": "recorded"}}));

    let (outcome, _) = against(
        script,
        new_session(json!({"_meta": {"systemPrompt": "sent"}})),
    )
    .await;

    assert_eq!(
        outcome.unwrap_err().message,
        "JP's `session/new` differs from the recording at `/params/_meta/systemPrompt`: recorded \
         \"recorded\", sent \"sent\""
    );
}

/// The tool host listens on a port picked per run, and a replay points the
/// agent at an address nothing answers.
#[tokio::test]
async fn the_tool_hosts_address_is_not_compared() {
    let script = new_session_script(&json!({
        "mcpServers": [{"type": "http", "name": "jp", "url": "http://127.0.0.1:52586/mcp"}]
    }));

    let (outcome, _) = against(
        script,
        new_session(json!({
            "mcpServers": [{"type": "http", "name": "jp", "url": "http://127.0.0.1:1/mcp"}]
        })),
    )
    .await;

    outcome.unwrap();
}

/// A recording signs in through a named login and a replay through none, so the
/// environment that selects the login differs and nothing else does.
#[tokio::test]
async fn the_login_environment_is_not_compared() {
    let env = |login: Value| json!({"_meta": {"claudeCode": {"options": {"env": login}}}});
    let script = new_session_script(&env(json!({
        "DISABLE_AUTO_COMPACT": "1",
        "CLAUDE_CONFIG_DIR": "[redacted]",
        "CLAUDE_SECURESTORAGE_CONFIG_DIR": "[redacted]",
        "CLAUDE_CODE_PROJECT_DIR_NAME": "jp-aux-0123"
    })));

    let (outcome, _) = against(
        script,
        new_session(env(json!({"DISABLE_AUTO_COMPACT": "1"}))),
    )
    .await;

    outcome.unwrap();
}

/// The rest of the environment is JP's choice, and is compared.
#[tokio::test]
async fn an_environment_jp_chose_differently_is_reported() {
    let env = |value| json!({"_meta": {"claudeCode": {"options": {"env": {"DISABLE_AUTO_COMPACT": value}}}}});
    let script = new_session_script(&env("1"));

    let (outcome, _) = against(script, new_session(env("0"))).await;

    assert_eq!(
        outcome.unwrap_err().message,
        "JP's `session/new` differs from the recording at \
         `/params/_meta/claudeCode/options/env/DISABLE_AUTO_COMPACT`: recorded \"1\", sent \"0\""
    );
}

#[test]
fn tool_results_are_read_by_call_id() {
    let result = |content: Value, is_error: Option<bool>| {
        let mut block = json!({"type": "tool_result", "tool_use_id": "", "content": content});
        if let Some(is_error) = is_error {
            block["is_error"] = json!(is_error);
        }
        block
    };
    let sdk = |id: &str, block: Value| {
        let mut block = block;
        block["tool_use_id"] = json!(id);
        agent(json!({
            "jsonrpc": "2.0",
            "method": "_claude/sdkMessage",
            "params": {"message": {"type": "user", "message": {"content": [block]}}}
        }))
    };
    let frames = vec![
        sdk(
            "toolu_a",
            result(json!([{"type": "text", "text": "working!"}]), None),
        ),
        sdk("toolu_b", result(json!("the disk is full."), Some(true))),
        // An assistant message names calls too, and holds no result.
        agent(json!({
            "jsonrpc": "2.0",
            "method": "_claude/sdkMessage",
            "params": {"message": {"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "toolu_c", "name": "run_me", "input": {}}
            ]}}}
        })),
    ];

    assert_eq!(
        tool_results(&frames),
        HashMap::from([
            ("toolu_a".to_owned(), Ok("working!".to_owned())),
            ("toolu_b".to_owned(), Err("the disk is full.".to_owned())),
        ])
    );
}

#[tokio::test]
async fn a_script_that_runs_out_says_so() {
    let script = vec![
        jp(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
        agent(json!({"jsonrpc": "2.0", "id": 1, "result": null})),
    ];
    let foreground: Foreground = Box::new(move |peer| {
        Box::pin(async move {
            peer.request(Ping).await?;
            peer.request(Pong).await?;
            Ok(())
        })
    });

    let (outcome, _) = against(script, foreground).await;

    assert_eq!(
        outcome.unwrap_err().message,
        "JP sent `pong` after the recording ended"
    );
}

#[test]
fn a_missing_recording_names_the_path_it_wanted() {
    let error = read("no-such-conversation").unwrap_err();

    // Compared by path component rather than as a string, so the separator the
    // platform joins with does not matter.
    let wanted = fixture("no-such-conversation");
    assert!(
        wanted.ends_with("tests/fixtures/acp/no-such-conversation.jsonl"),
        "{}",
        wanted.display()
    );
    assert!(
        error.starts_with(&format!("Recording not found at {}: ", wanted.display())),
        "{error}"
    );
}

#[test]
fn a_recorded_conversation_reads_back_as_it_was_observed() {
    let directory = camino_tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/traffic.jsonl");
    let tap = recorder(path.as_std_path());

    tap.observe(Side::Jp, &json!({"id": 1, "method": "ping"}));
    tap.observe(Side::Agent, &json!({"id": 1, "result": null}));

    let recorded = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();

    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].from, Side::Jp);
    assert_eq!(recorded[0].message, json!({"id": 1, "method": "ping"}));
    assert_eq!(recorded[1].from, Side::Agent);
    assert_eq!(recorded[1].message, json!({"id": 1, "result": null}));
}

/// The recorder and the replayer are two halves of one format, written apart.
/// Recording a live exchange and then replaying the file has to reach the
/// foreground with the answer the live agent gave, or one half is writing what
/// the other cannot read.
#[tokio::test]
async fn what_the_recorder_writes_is_what_the_replayer_reads() {
    let directory = camino_tempfile::tempdir().unwrap();
    let path = directory.path().join("traffic.jsonl");

    // An agent that answers whatever it is asked, over a real pipe, observed by
    // the same tap the production path installs under `RECORD`.
    let (jp_writes, agent_reads) = tokio::io::duplex(1 << 16);
    let (agent_writes, jp_reads) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

        let mut lines = tokio::io::BufReader::new(agent_reads).lines();
        let mut writes = agent_writes;
        while let Ok(Some(line)) = lines.next_line().await {
            let asked: Value = serde_json::from_str(&line).unwrap();
            let reply = json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"pong": true}});
            let mut line = serde_json::to_vec(&reply).unwrap();
            line.push(b'\n');
            writes.write_all(&line).await.unwrap();
            writes.flush().await.unwrap();
        }
    });

    let live = Arc::new(Mutex::new(None));
    timeout(
        Duration::from_secs(5),
        drive(
            jp_writes,
            jp_reads,
            recorder(path.as_std_path()),
            handler(Value::Null, Arc::default()),
            ping_into(live.clone()),
        ),
    )
    .await
    .expect("the recorded connection did not settle")
    .unwrap();

    let replayed = Arc::new(Mutex::new(None));
    let script = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let (outcome, _) = against(script, ping_into(replayed.clone())).await;
    outcome.unwrap();

    let live = live.lock().unwrap_or_else(PoisonError::into_inner).take();
    assert_eq!(live, Some(json!({"pong": true})));
    assert_eq!(
        replayed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
        live
    );
}

/// A query opens a connection per request, and all of them belong in one
/// recording: a per-connection truncation would leave only the last.
#[test]
fn successive_connections_accumulate_in_one_recording() {
    let directory = camino_tempfile::tempdir().unwrap();
    let path = directory.path().join("traffic.jsonl");

    let first = recorder(path.as_std_path());
    first.observe(Side::Jp, &json!({"method": "one"}));
    let second = recorder(path.as_std_path());
    second.observe(Side::Jp, &json!({"method": "two"}));
    // Interleaved, since a connection stays open while the next one starts.
    first.observe(Side::Agent, &json!({"result": "one"}));

    let recorded = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();

    assert_eq!(
        recorded
            .iter()
            .map(|entry| (entry.connection, entry.message.clone()))
            .collect::<Vec<_>>(),
        [
            (0, json!({"method": "one"})),
            (1, json!({"method": "two"})),
            (0, json!({"result": "one"})),
        ]
    );
}

/// A recording arrives interleaved, since one connection stays open while the
/// next begins.
/// Each script has to come back whole and in order regardless.
#[test]
fn a_recording_splits_into_one_script_per_connection() {
    let second = |message| Framed {
        connection: 1,
        from: Side::Jp,
        message,
    };
    let script = vec![
        jp(json!({"method": "first-a"})),
        second(json!({"method": "second-a"})),
        jp(json!({"method": "first-b"})),
        second(json!({"method": "second-b"})),
    ];

    let scripts = connections(script);

    assert_eq!(scripts.len(), 2);
    assert_eq!(
        scripts[0]
            .iter()
            .map(|entry| entry.message["method"].clone())
            .collect::<Vec<_>>(),
        [json!("first-a"), json!("first-b")]
    );
    assert_eq!(
        scripts[1]
            .iter()
            .map(|entry| entry.message["method"].clone())
            .collect::<Vec<_>>(),
        [json!("second-a"), json!("second-b")]
    );
}

#[test]
fn an_empty_recording_splits_into_no_scripts() {
    assert!(connections(Vec::new()).is_empty());
}

/// A recording is committed, so what identifies the account that made it and
/// the machine it ran on has to be gone before it reaches the file, not after
/// somebody remembers.
#[test]
fn what_identifies_the_recorder_never_reaches_the_file() {
    let directory = camino_tempfile::tempdir().unwrap();
    let path = directory.path().join("traffic.jsonl");
    let tap = recorder(path.as_std_path());

    tap.observe(
        Side::Agent,
        &json!({
            "method": "_auth/status_update",
            "params": {"authStatus": {"kind": "account", "account": {
                "email": "someone@example.com",
                "organization": "Example Inc",
                "plan": "Claude Max",
            }}},
        }),
    );
    tap.observe(
        Side::Jp,
        &json!({"method": "session/load", "params": {"cwd": "/home/someone/work"}}),
    );
    tap.observe(
        Side::Agent,
        &json!({"method": "_claude/sdkMessage", "params": {"message": {
            "cwd": "/home/someone/work",
            "original_cwd": "/home/someone/work/crate",
        }}}),
    );
    tap.observe(
        Side::Jp,
        &json!({"method": "session/new", "params": {"_meta": {"claudeCode": {"options": {"env": {
            "CLAUDE_CONFIG_DIR": "/home/someone/.local/share/jp/claude/work",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR": "/home/someone/.local/share/jp/claude/work",
            "CLAUDE_CODE_SHELL": "/home/someone/.nix-profile/bin/zsh",
            "DISABLE_TELEMETRY": "1",
        }}}}}}),
    );

    let contents = std::fs::read_to_string(&path).unwrap();
    let recorded = parse(&contents).unwrap();

    assert_eq!(
        recorded[0].message["params"]["authStatus"]["account"],
        json!({
            "email": "[redacted]",
            "organization": "[redacted]",
            // The plan sits beside the two redacted fields and says nothing
            // about who holds it, so losing it would cost the recording detail
            // for nothing.
            "plan": "Claude Max",
        })
    );
    assert_eq!(recorded[1].message["params"]["cwd"], json!("[redacted]"));
    assert_eq!(
        recorded[2].message["params"]["message"]["cwd"],
        json!("[redacted]")
    );
    assert_eq!(
        recorded[2].message["params"]["message"]["original_cwd"],
        json!("[redacted]")
    );
    assert_eq!(
        recorded[3].message["params"]["_meta"]["claudeCode"]["options"]["env"],
        json!({
            "CLAUDE_CONFIG_DIR": "[redacted]",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR": "[redacted]",
            "CLAUDE_CODE_SHELL": "[redacted]",
            // The rest of the environment is JP's own settings, the same on
            // every machine.
            "DISABLE_TELEMETRY": "1",
        })
    );
    assert!(!contents.contains("someone"), "{contents}");
    assert!(!contents.contains("Example Inc"), "{contents}");
}

/// Claude Code also reports the login as a list of accounts, each naming its
/// organization, which by default is the account's email address.
#[test]
fn every_listed_account_is_redacted() {
    let directory = camino_tempfile::tempdir().unwrap();
    let path = directory.path().join("traffic.jsonl");
    let tap = recorder(path.as_std_path());

    tap.observe(
        Side::Agent,
        &json!({
            "method": "auth/status_update",
            "params": {"state": "authenticated", "accounts": [
                {
                    "label": "Claude Max",
                    "active": true,
                    "organization": "someone@example.com's Organization",
                    "_meta": {"claudeCode": {"kind": "account", "plan": "max"}},
                },
                {
                    "label": "Claude Pro",
                    "active": false,
                    "email": "other@example.com",
                    "organization": "Example Inc",
                },
            ]},
        }),
    );

    let contents = std::fs::read_to_string(&path).unwrap();
    let recorded = parse(&contents).unwrap();

    assert_eq!(
        recorded[0].message["params"]["accounts"],
        json!([
            {
                "label": "Claude Max",
                "active": true,
                "organization": "[redacted]",
                "_meta": {"claudeCode": {"kind": "account", "plan": "max"}},
            },
            {
                "label": "Claude Pro",
                "active": false,
                "email": "[redacted]",
                "organization": "[redacted]",
            },
        ])
    );
    assert!(!contents.contains("example.com"), "{contents}");
    assert!(!contents.contains("Example Inc"), "{contents}");
}

/// A message that simply lacks a redacted field is the common case, and has to
/// pass through rather than grow one.
#[test]
fn redaction_does_not_invent_fields_a_message_lacks() {
    let mut message = json!({"method": "initialize", "params": {"protocolVersion": 1}});
    let before = message.clone();

    for path in SENSITIVE {
        redact(&mut message, path);
    }

    assert_eq!(message, before);
}

#[test]
fn a_malformed_line_is_reported_by_number() {
    let contents = "{\"from\":\"jp\",\"message\":{}}\n\nnot json\n";

    let error = parse(contents).unwrap_err();

    assert!(
        error.starts_with("line 3: not a framed message: "),
        "{error}"
    );
}

fn initialized(adapter: &str) -> Framed {
    agent(json!({"jsonrpc": "2.0", "id": 1, "result": {"agentInfo": {"version": adapter}}}))
}

fn system_init(claude: &str) -> Framed {
    agent(json!({
        "jsonrpc": "2.0",
        "method": "_claude/sdkMessage",
        "params": {"message": {"type": "system", "subtype": "init", "claude_code_version": claude}}
    }))
}

// The expected messages name the pinned versions, so they are built from the
// constants: a version bump must not fail these tests, only stale recordings.

#[test]
fn a_recording_of_the_pinned_releases_is_accepted() {
    let script = [initialized(ADAPTER_VERSION), system_init(CLAUDE_VERSION)];

    assert_eq!(check_versions(&script), Ok(()));
}

#[test]
fn a_recording_of_another_adapter_is_rejected() {
    let script = [initialized("0.81.0")];

    assert_eq!(
        check_versions(&script),
        Err(format!(
            "recorded with claude-agent-acp 0.81.0, but JP pins {ADAPTER_VERSION}; record it \
             again with `RECORD=1`"
        ))
    );
}

#[test]
fn a_recording_of_another_claude_code_is_rejected() {
    let script = [initialized(ADAPTER_VERSION), system_init("2.1.257")];

    assert_eq!(
        check_versions(&script),
        Err(format!(
            "recorded with Claude Code 2.1.257, but JP pins {CLAUDE_VERSION}; record it again \
             with `RECORD=1`"
        ))
    );
}

// A version reported by JP's own messages proves nothing about the agent.
#[test]
fn a_recording_without_an_adapter_version_is_rejected() {
    let script = [
        jp(
            json!({"jsonrpc": "2.0", "id": 1, "result": {"agentInfo": {"version": ADAPTER_VERSION}}}),
        ),
        system_init(CLAUDE_VERSION),
    ];

    assert_eq!(
        check_versions(&script),
        Err("no `initialize` answer reports the adapter version".to_owned())
    );
}

#[test]
fn a_framed_message_round_trips_through_its_line() {
    let line =
        serde_json::to_string(&agent(json!({"jsonrpc": "2.0", "method": "notice"}))).unwrap();

    assert_eq!(
        line,
        r#"{"connection":0,"from":"agent","message":{"jsonrpc":"2.0","method":"notice"}}"#
    );

    let parsed: Framed = serde_json::from_str(&line).unwrap();
    assert_eq!(parsed.from, Side::Agent);
    assert_eq!(parsed.message["method"], "notice");
}
