//! Connecting to MCP servers configured with `type = "http"`.

use std::{
    collections::HashSet,
    future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Request,
    http::{Method, Response, StatusCode},
    routing::any,
};
use indexmap::IndexMap;
use jp_config::providers::mcp::{HttpConfig, McpProviderConfig, StdioConfig};
use jp_test::env_var::EnvVarGuard;
use serde_json::{Value, json};
use serial_test::serial;
use tokio::{
    net::TcpListener,
    runtime::Handle,
    sync::Notify,
    task::JoinHandle,
    time::{sleep, timeout},
};

use crate::{
    Client, Error,
    client::{Startup, bearer_token, connect_http, parse_url},
    id::McpServerId,
};

fn http_config(url: &str, bearer_token_env: Option<&str>, optional: bool) -> HttpConfig {
    HttpConfig {
        url: url.to_owned(),
        bearer_token_env: bearer_token_env.map(str::to_owned),
        optional,
        startup_timeout_secs: 10,
    }
}

/// Requests a fake server received: the HTTP method, the JSON-RPC method of a
/// POST, the `Authorization` header, and the JSON-RPC `params`.
type Received = Arc<Mutex<Vec<(Method, Option<String>, Option<String>, Value)>>>;

/// A minimal MCP server with one tool, `transactions`, that hands out the
/// session id `session-1`.
///
/// When `token` is set, a request without `Authorization: Bearer <token>` is
/// answered with `401`.
async fn fake_server(token: Option<&'static str>) -> (String, Received, JoinHandle<()>) {
    serve_fake(token, Some("session-1"), None).await
}

/// [`fake_server`], but stateless: no response carries an `Mcp-Session-Id`.
async fn fake_stateless_server(token: Option<&'static str>) -> (String, Received, JoinHandle<()>) {
    serve_fake(token, None, None).await
}

/// [`fake_server`], but a `stall` request is never answered.
async fn fake_stalling_server(stall: &'static str) -> (String, Received, JoinHandle<()>) {
    serve_fake(None, Some("session-1"), Some(stall)).await
}

async fn serve_fake(
    token: Option<&'static str>,
    session: Option<&'static str>,
    stall: Option<&'static str>,
) -> (String, Received, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let received = Received::default();

    let router = Router::new().route(
        "/mcp",
        any({
            let received = received.clone();
            move |request: Request| answer(request, token, session, stall, received.clone())
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    (url, received, task)
}

async fn answer(
    request: Request,
    token: Option<&str>,
    session: Option<&str>,
    stall: Option<&str>,
    received: Received,
) -> Response<Body> {
    let method = request.method().clone();
    let auth = request
        .headers()
        .get("authorization")
        .map(|value| value.to_str().unwrap().to_owned());
    let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
    let message: Option<Value> = serde_json::from_slice(&body).ok();
    let rpc_method = message
        .as_ref()
        .and_then(|message| message["method"].as_str())
        .map(str::to_owned);
    let params = message
        .as_ref()
        .map_or(Value::Null, |message| message["params"].clone());
    received
        .lock()
        .unwrap()
        .push((method.clone(), rpc_method.clone(), auth.clone(), params));

    let status = |status: StatusCode| Response::builder().status(status).body(Body::empty());
    if let Some(token) = token
        && auth != Some(format!("Bearer {token}"))
    {
        return status(StatusCode::UNAUTHORIZED).unwrap();
    }
    if method == Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED).unwrap();
    }
    if method == Method::DELETE {
        return status(StatusCode::OK).unwrap();
    }
    if stall.is_some() && rpc_method.as_deref() == stall {
        return future::pending().await;
    }

    let message = message.unwrap();
    // A notification gets no answer.
    let Some(result) = rpc_result(rpc_method.as_deref(), &message) else {
        return status(StatusCode::ACCEPTED).unwrap();
    };

    let mut response = Response::builder().header("content-type", "application/json");
    if let Some(session) = session {
        response = response.header("mcp-session-id", session);
    }
    response
        .body(Body::from(
            json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }).to_string(),
        ))
        .unwrap()
}

/// The fake server's result for a JSON-RPC `method`, or `None` for one it does
/// not answer.
fn rpc_result(method: Option<&str>, message: &Value) -> Option<Value> {
    let result = match method? {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "fake", "version": "0" },
        }),
        "tools/list" => json!({
            "tools": [{
                "name": "transactions",
                "description": "List bank transactions.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "period": { "type": "string" } },
                    "required": ["period"],
                },
            }],
        }),
        "tools/call" => json!({ "content": [{ "type": "text", "text": "ok" }] }),
        _ => return None,
    };

    Some(result)
}

#[tokio::test]
async fn every_request_carries_the_bearer_token() {
    let (url, received, server) = fake_server(Some("secret")).await;

    let service = connect_http(
        &McpServerId::new("moneybird"),
        &http_config(&url, Some("UNUSED"), false),
        Some("secret".to_owned()),
    )
    .await
    .unwrap();
    let tools = service.peer().list_all_tools().await.unwrap();
    service.cancel().await.unwrap();

    assert_eq!(
        tools
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<Vec<_>>(),
        vec!["transactions"]
    );
    let received = received.lock().unwrap();
    let posts: Vec<_> = received
        .iter()
        .filter(|(method, ..)| method == Method::POST)
        .map(|(_, rpc, ..)| rpc.as_deref())
        .collect();
    assert_eq!(posts, vec![
        Some("initialize"),
        Some("notifications/initialized"),
        Some("tools/list"),
    ]);
    assert!(
        received
            .iter()
            .all(|(_, _, auth, _)| auth.as_deref() == Some("Bearer secret")),
        "a request went out without the token: {received:?}"
    );
    server.abort();
}

#[tokio::test]
async fn a_stateless_server_needs_no_session() {
    let (url, received, server) = fake_stateless_server(Some("secret")).await;
    let service = connect_http(
        &McpServerId::new("moneybird"),
        &http_config(&url, None, false),
        Some("secret".to_owned()),
    )
    .await
    .unwrap();

    let tools = service.peer().list_all_tools().await.unwrap();
    service.cancel().await.unwrap();

    assert_eq!(
        tools
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<Vec<_>>(),
        vec!["transactions"]
    );
    // Without a session there is no event stream to open (GET) and nothing to
    // close (DELETE): every request is a POST.
    let requests: Vec<_> = received
        .lock()
        .unwrap()
        .iter()
        .map(|(method, rpc, ..)| (method.to_string(), rpc.clone()))
        .collect();
    assert_eq!(requests, vec![
        ("POST".to_owned(), Some("initialize".to_owned())),
        (
            "POST".to_owned(),
            Some("notifications/initialized".to_owned())
        ),
        ("POST".to_owned(), Some("tools/list".to_owned())),
    ]);
    server.abort();
}

#[tokio::test]
async fn a_rejected_token_fails_the_handshake() {
    let (url, _, server) = fake_server(Some("secret")).await;

    let error = connect_http(
        &McpServerId::new("moneybird"),
        &http_config(&url, None, false),
        Some("wrong".to_owned()),
    )
    .await
    .expect_err("a 401 must fail the handshake");

    let Error::InitializeError { cmd, error, stderr } = error else {
        panic!("expected InitializeError, got: {error:?}");
    };
    assert_eq!(cmd, url);
    assert_eq!(stderr, "");
    // The text below comes from reqwest and rmcp; only the status is ours to
    // pin.
    assert!(error.contains("401"), "expected the status in: {error}");
    server.abort();
}

#[tokio::test]
async fn a_tool_definition_comes_from_an_http_server() {
    let (url, _, server) = fake_server(None).await;
    let client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config(&url, None, false)),
    )]));

    let tools = client.tools(&McpServerId::new("moneybird")).await.unwrap();

    assert_eq!(tools.len(), 1);
    let tool = &tools[0];
    assert_eq!(tool.name, "transactions");
    assert_eq!(tool.description.as_deref(), Some("List bank transactions."));
    assert_eq!(
        Value::Object(tool.input_schema.as_ref().clone()),
        json!({
            "type": "object",
            "properties": { "period": { "type": "string" } },
            "required": ["period"],
        })
    );
    server.abort();
}

#[tokio::test]
async fn a_tool_call_sends_no_jp_metadata_to_an_http_server() {
    let (url, received, server) = fake_server(None).await;
    let server_id = McpServerId::new("moneybird");
    let mut client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config(&url, None, false)),
    )]));
    let mut startup = client
        .run_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    startup.joins.join_next().await.unwrap().unwrap().unwrap();

    // Another conversation names the same server as a stdio one while this
    // service keeps running. The service is still the HTTP connection.
    client
        .set_servers(IndexMap::from([(
            "moneybird".to_owned(),
            McpProviderConfig::Stdio(StdioConfig {
                command: "unused".into(),
                arguments: vec![],
                variables: vec![],
                checksum: None,
                optional: false,
                startup_timeout_secs: 60,
            }),
        )]))
        .await;

    let meta = json!({ "computer.jp/context": { "root": "/Users/jean/work" } });
    let result = client
        .call_tool(
            "transactions",
            "moneybird",
            &json!({ "period": "2026" }),
            meta.as_object().cloned(),
        )
        .await
        .unwrap();

    assert_eq!(
        serde_json::to_value(&result.content).unwrap(),
        json!([{ "type": "text", "text": "ok" }])
    );
    let calls: Vec<_> = received
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, rpc, ..)| rpc.as_deref() == Some("tools/call"))
        .map(|(.., params)| params.clone())
        .collect();
    // rmcp adds the progress token itself.
    assert_eq!(calls, vec![json!({
        "_meta": { "progressToken": 0 },
        "name": "transactions",
        "arguments": { "period": "2026" },
    })]);
    server.abort();
}

/// Wait until the fake server has received a `method` request.
async fn received_request(received: &Received, method: &str) {
    let seen = || {
        received
            .lock()
            .unwrap()
            .iter()
            .any(|(_, rpc, ..)| rpc.as_deref() == Some(method))
    };

    timeout(Duration::from_secs(5), async {
        while !seen() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the server never received `{method}`"));
}

#[tokio::test]
async fn a_stalled_tool_listing_holds_no_lock() {
    let (url, received, server) = fake_stalling_server("tools/list").await;
    let mut config = http_config(&url, None, false);
    config.startup_timeout_secs = 0;
    let client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(config),
    )]));

    let lookup = tokio::spawn({
        let client = client.clone();
        async move { client.tools(&McpServerId::new("moneybird")).await }
    });
    received_request(&received, "tools/list").await;

    // A plugin host sets the servers before every turn, so a lookup that
    // stalls while holding the map would stall every other conversation.
    timeout(Duration::from_secs(5), client.set_servers(IndexMap::new()))
        .await
        .expect("set_servers waited on a stalled tool listing");

    lookup.abort();
    server.abort();
}

#[tokio::test]
async fn a_stalled_tool_listing_times_out() {
    let (url, _, server) = fake_stalling_server("tools/list").await;
    let mut config = http_config(&url, None, false);
    config.startup_timeout_secs = 1;
    let client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(config),
    )]));

    let server_id = McpServerId::new("moneybird");
    let error = timeout(Duration::from_secs(10), client.tools(&server_id))
        .await
        .expect("the tool listing was never given up on")
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "MCP server moneybird did not list its tools within 1s"
    );
    server.abort();
}

#[tokio::test]
#[serial(env_vars)]
async fn a_local_server_is_reached_without_the_proxy() {
    // Nothing listens on port 1, so a request sent through this proxy fails.
    let _proxy = EnvVarGuard::set("HTTP_PROXY", "http://127.0.0.1:1");
    let _no_proxy = EnvVarGuard::remove("NO_PROXY");
    let _no_proxy_lowercase = EnvVarGuard::remove("no_proxy");
    let (url, received, server) = fake_server(Some("secret")).await;

    let service = connect_http(
        &McpServerId::new("moneybird"),
        &http_config(&url, None, false),
        Some("secret".to_owned()),
    )
    .await
    .unwrap();
    service.cancel().await.unwrap();

    let first = received.lock().unwrap().first().cloned();
    assert_eq!(
        first.map(|(method, rpc, auth, _)| (method, rpc, auth)),
        Some((
            Method::POST,
            Some("initialize".to_owned()),
            Some("Bearer secret".to_owned())
        ))
    );
    server.abort();
}

#[tokio::test]
async fn an_unreachable_optional_http_server_is_skipped() {
    // Port 1 is reserved and has no listener, so the connection is refused.
    let server_id = McpServerId::new("moneybird");
    let mut client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config("http://127.0.0.1:1/mcp", None, true)),
    )]));

    let mut startup = client
        .run_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();

    let outcome = startup.joins.join_next().await.unwrap().unwrap().unwrap();
    assert_eq!(outcome, Startup::Skipped(server_id.clone()));
    assert!(!client.is_running(&server_id).await);
}

#[tokio::test]
async fn a_leased_server_stops_when_its_last_lease_is_released() {
    let (url, _received, server) = fake_server(None).await;
    let server_id = McpServerId::new("moneybird");
    let mut client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config(&url, None, false)),
    )]));

    let (mut startup, first) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    startup.joins.join_next().await.unwrap().unwrap().unwrap();

    // Already running, so the second lease starts nothing.
    let (startup, second) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    assert_eq!(startup.pending, []);

    first.release().await;
    assert!(client.is_running(&server_id).await);

    second.release().await;
    assert!(!client.is_running(&server_id).await);

    server.abort();
}

#[tokio::test]
async fn a_lease_taken_after_the_last_release_starts_the_server_again() {
    let (url, _received, server) = fake_server(None).await;
    let server_id = McpServerId::new("moneybird");
    let mut client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config(&url, None, false)),
    )]));

    let (mut startup, lease) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    startup.joins.join_next().await.unwrap().unwrap().unwrap();
    lease.release().await;

    let (mut startup, lease) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    assert_eq!(startup.pending, vec![server_id.clone()]);
    startup.joins.join_next().await.unwrap().unwrap().unwrap();
    assert!(client.is_running(&server_id).await);

    lease.release().await;
    server.abort();
}

/// Fake MCP server for testing two overlapping startups.
///
/// Responds to the first `initialize` immediately with `session-1`, and holds
/// the second until `release` is notified before responding with `session-2`.
struct TwoSessions {
    url: String,

    /// Session IDs recorded for each incoming `tools/call` request, in order.
    called_sessions: Arc<Mutex<Vec<String>>>,
    release: Arc<Notify>,
    task: JoinHandle<()>,
}

async fn two_session_server() -> TwoSessions {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let called = Arc::new(Mutex::new(vec![]));
    let release = Arc::new(Notify::new());
    let initialized = Arc::new(AtomicUsize::new(0));

    let router = Router::new().route(
        "/mcp",
        any({
            let (called, release) = (called.clone(), release.clone());
            move |request: Request| {
                answer_in_session(
                    request,
                    initialized.clone(),
                    called.clone(),
                    release.clone(),
                )
            }
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    TwoSessions {
        url,
        called_sessions: called,
        release,
        task,
    }
}

async fn answer_in_session(
    request: Request,
    initialized: Arc<AtomicUsize>,
    called: Arc<Mutex<Vec<String>>>,
    release: Arc<Notify>,
) -> Response<Body> {
    let status = |status: StatusCode| Response::builder().status(status).body(Body::empty());
    if request.method() == Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED).unwrap();
    }
    if request.method() == Method::DELETE {
        return status(StatusCode::OK).unwrap();
    }

    let session_id = request
        .headers()
        .get("mcp-session-id")
        .map(|value| value.to_str().unwrap().to_owned());
    let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
    let message: Value = serde_json::from_slice(&body).unwrap();
    let rpc_method = message["method"].as_str();

    let session = match rpc_method {
        Some("initialize") => {
            let number = initialized.fetch_add(1, Ordering::SeqCst) + 1;
            if number == 2 {
                release.notified().await;
            }
            Some(format!("session-{number}"))
        }
        Some("tools/call") => {
            called.lock().unwrap().push(session_id.clone().unwrap());
            session_id
        }
        _ => session_id,
    };

    // JSON-RPC notifications receive 202 Accepted with no body.
    let Some(result) = rpc_result(rpc_method, &message) else {
        return status(StatusCode::ACCEPTED).unwrap();
    };

    Response::builder()
        .header("content-type", "application/json")
        .header("mcp-session-id", session.unwrap())
        .body(Body::from(
            json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }).to_string(),
        ))
        .unwrap()
}

/// Overlapping leases both start a server that is still initializing.
/// The second startup must not replace the first connection once it is already
/// in use.
#[tokio::test]
async fn a_startup_that_finishes_second_keeps_the_connection_in_use() {
    let fake = two_session_server().await;
    let server_id = McpServerId::new("moneybird");
    let mut client = Client::new(IndexMap::from([(
        "moneybird".to_owned(),
        McpProviderConfig::Http(http_config(&fake.url, None, false)),
    )]));
    let call = |client: Client| async move {
        client
            .call_tool(
                "transactions",
                "moneybird",
                &json!({ "period": "2026" }),
                None,
            )
            .await
            .unwrap();
    };

    let (mut first, first_lease) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    let (mut second, second_lease) = client
        .lease_services(HashSet::from([server_id.clone()]), Handle::current())
        .await
        .unwrap();
    assert_eq!(
        second.pending,
        vec![server_id.clone()],
        "the first startup is still under way, so the second lease starts the server too"
    );

    // One startup finishes, and a turn calls a tool on its connection.
    timeout(Duration::from_secs(5), async {
        while !client.is_running(&server_id).await {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("one of the two startups finishes");
    call(client.clone()).await;

    // The other startup finishes while that connection is in use.
    fake.release.notify_one();
    for startup in [&mut first, &mut second] {
        let finished = timeout(Duration::from_secs(5), startup.joins.join_next())
            .await
            .expect("the startup finishes");
        assert_eq!(
            finished.unwrap().unwrap().unwrap(),
            Startup::Ready(server_id.clone())
        );
    }
    call(client.clone()).await;

    assert_eq!(*fake.called_sessions.lock().unwrap(), [
        "session-1",
        "session-1"
    ]);

    first_lease.release().await;
    second_lease.release().await;
    fake.task.abort();
}

#[test]
fn an_unset_token_variable_is_an_error() {
    let config = http_config(
        "https://example.com/mcp",
        Some("JP_MCP_TESTS_NEVER_SET_BEARER_TOKEN"),
        false,
    );

    let error = bearer_token(&McpServerId::new("moneybird"), &config).unwrap_err();

    assert_eq!(
        error.to_string(),
        "MCP server moneybird needs a bearer token in the environment variable \
         JP_MCP_TESTS_NEVER_SET_BEARER_TOKEN, which is unset or empty"
    );
}

#[test]
fn no_token_variable_sends_no_token() {
    let config = http_config("https://example.com/mcp", None, false);

    let token = bearer_token(&McpServerId::new("moneybird"), &config).unwrap();

    assert_eq!(token, None);
}

#[test]
fn https_and_local_http_urls_are_accepted() {
    let id = McpServerId::new("x");

    for url in [
        "https://moneybird.com/mcp/v1/read_only",
        "http://localhost:8080/mcp",
        "http://127.0.0.1:8080/mcp",
        "http://[::1]:8080/mcp",
    ] {
        assert_eq!(parse_url(&id, url).unwrap().as_str(), url);
    }
}

#[test]
fn plain_http_to_another_host_is_rejected() {
    let error = parse_url(&McpServerId::new("x"), "http://example.com/mcp").unwrap_err();

    assert_eq!(
        error.to_string(),
        "Invalid URL for MCP server x: http://example.com/mcp: plain `http` is only allowed for a \
         server on this machine; use `https`"
    );
}

#[test]
fn other_schemes_are_rejected() {
    let error = parse_url(&McpServerId::new("x"), "ws://example.com/mcp").unwrap_err();

    assert_eq!(
        error.to_string(),
        "Invalid URL for MCP server x: ws://example.com/mcp: unsupported scheme `ws`; use `https`"
    );
}

#[test]
fn an_unparseable_url_is_rejected() {
    let error = parse_url(&McpServerId::new("x"), "moneybird.com/mcp").unwrap_err();

    assert_eq!(
        error.to_string(),
        "Invalid URL for MCP server x: moneybird.com/mcp: relative URL without a base"
    );
}
