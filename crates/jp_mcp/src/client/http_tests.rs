use std::{
    convert::Infallible,
    sync::atomic::{AtomicUsize, Ordering},
};

use axum::{Router, body::Body, extract::Request, http::Response, routing::any};
use futures::stream;
use reqwest::StatusCode;
use serde_json::json;
use serial_test::serial;
use tokio::{net::TcpListener, task::JoinHandle};

use super::*;

async fn fixture(
    status: StatusCode,
    content_type: &'static str,
    body: &'static str,
) -> (Arc<str>, JoinHandle<()>) {
    fixture_with(status, content_type, move || Body::from(body)).await
}

/// A server answering every request with `status`, `content_type`, and a body
/// `body` builds per request.
async fn fixture_with(
    status: StatusCode,
    content_type: &'static str,
    body: impl Fn() -> Body + Clone + Send + Sync + 'static,
) -> (Arc<str>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url: Arc<str> = format!("http://{}/mcp", listener.local_addr().unwrap()).into();
    let router = Router::new().route(
        "/mcp",
        any(move |request: Request| async move {
            assert_eq!(request.headers()["mcp-session-id"], "session-1");
            assert_eq!(request.headers()["mcp-protocol-version"], "2025-11-25");
            Response::builder()
                .status(status)
                .header("content-type", content_type)
                .body(body())
                .unwrap()
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (url, task)
}

fn headers() -> HashMap<HeaderName, HeaderValue> {
    HashMap::from([(
        HeaderName::from_static("mcp-protocol-version"),
        HeaderValue::from_static("2025-11-25"),
    )])
}

#[tokio::test]
async fn post_decodes_json_response() {
    let (url, server) = fixture(
        StatusCode::OK,
        "application/json; charset=utf-8",
        r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#,
    )
    .await;
    let message =
        serde_json::from_value(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
            .unwrap();
    let result = HttpClient::loopback()
        .unwrap()
        .post_message(url, message, Some("session-1".into()), None, headers())
        .await
        .unwrap();
    let StreamableHttpPostResponse::Json(message, session) = result else {
        panic!("expected JSON response")
    };
    assert_eq!(session, None);
    assert_eq!(
        serde_json::to_value(message).unwrap(),
        json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}})
    );
    server.abort();
}

#[tokio::test]
async fn expired_session_is_not_a_new_request() {
    let (url, server) = fixture(StatusCode::NOT_FOUND, "text/plain", "expired").await;
    let message =
        serde_json::from_value(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
            .unwrap();
    let result = HttpClient::loopback()
        .unwrap()
        .post_message(url, message, Some("session-1".into()), None, headers())
        .await;
    assert!(matches!(result, Err(StreamableHttpError::SessionExpired)));
    server.abort();
}

#[tokio::test]
async fn unsupported_stream_is_explicit() {
    let (url, server) = fixture(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "unsupported").await;
    let result = HttpClient::loopback()
        .unwrap()
        .get_stream(url, "session-1".into(), None, None, headers())
        .await;
    assert!(matches!(
        result,
        Err(StreamableHttpError::ServerDoesNotSupportSse)
    ));
    server.abort();
}

#[tokio::test]
async fn unsupported_deletion_is_explicit() {
    let (url, server) = fixture(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "unsupported").await;
    let result = HttpClient::loopback()
        .unwrap()
        .delete_session(url, "session-1".into(), None, headers())
        .await;
    assert!(matches!(
        result,
        Err(StreamableHttpError::ServerDoesNotSupportDeleteSession)
    ));
    server.abort();
}

#[tokio::test]
async fn get_stream_preserves_event_ids_and_data() {
    let (url, server) = fixture(
        StatusCode::OK,
        "text/event-stream",
        "id: event-1\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n",
    )
    .await;
    let mut stream = HttpClient::loopback()
        .unwrap()
        .get_stream(url, "session-1".into(), None, None, headers())
        .await
        .unwrap();
    let event = stream.next().await.unwrap().unwrap();
    assert_eq!(event.id.as_deref(), Some("event-1"));
    assert_eq!(
        event.data.as_deref(),
        Some(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
    );
    assert!(stream.next().await.is_none());
    server.abort();
}

/// A reqwest client that ignores the proxy variables, which a test elsewhere in
/// this binary sets.
fn direct() -> Client {
    Client::builder().no_proxy().build().unwrap()
}

/// A body sent in chunks with no `Content-Length`, so only counting the bytes
/// as they arrive can find it too large.
fn chunked(chunks: &'static [&'static str]) -> Body {
    Body::from_stream(stream::iter(
        chunks.iter().map(|chunk| Ok::<_, Infallible>(*chunk)),
    ))
}

fn list_tools() -> ClientJsonRpcMessage {
    serde_json::from_value(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .unwrap()
}

fn assert_too_large(result: Result<StreamableHttpPostResponse, StreamableHttpError<Error>>) {
    match result {
        Err(StreamableHttpError::UnexpectedServerResponse(message)) => {
            assert_eq!(message, "response body exceeds 16 bytes");
        }
        Err(other) => panic!("expected an oversized body error, got: {other}"),
        Ok(_) => panic!("expected an oversized body error, got a response"),
    }
}

#[tokio::test]
async fn json_body_over_the_declared_limit_is_rejected() {
    let (url, server) = fixture(
        StatusCode::OK,
        "application/json",
        r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#,
    )
    .await;

    let result = HttpClient::new(direct(), 16)
        .post_message(url, list_tools(), Some("session-1".into()), None, headers())
        .await;

    assert_too_large(result);
    server.abort();
}

#[tokio::test]
async fn streamed_json_body_over_the_limit_is_rejected() {
    let (url, server) = fixture_with(StatusCode::OK, "application/json", || {
        chunked(&[r#"{"jsonrpc":"2.0","#, r#""id":1,"result":{}}"#])
    })
    .await;

    let result = HttpClient::new(direct(), 16)
        .post_message(url, list_tools(), Some("session-1".into()), None, headers())
        .await;

    assert_too_large(result);
    server.abort();
}

#[tokio::test]
async fn streamed_json_body_within_the_limit_is_decoded() {
    let (url, server) = fixture_with(StatusCode::OK, "application/json", || {
        chunked(&[r#"{"jsonrpc":"2.0","#, r#""id":1,"result":{}}"#])
    })
    .await;

    let result = HttpClient::new(direct(), 64)
        .post_message(url, list_tools(), Some("session-1".into()), None, headers())
        .await
        .unwrap();

    let StreamableHttpPostResponse::Json(message, _) = result else {
        panic!("expected JSON response")
    };
    assert_eq!(
        serde_json::to_value(message).unwrap(),
        json!({"jsonrpc":"2.0","id":1,"result":{}})
    );
    server.abort();
}

#[tokio::test]
async fn an_oversized_event_ends_the_stream() {
    let (url, server) = fixture_with(StatusCode::OK, "text/event-stream", || {
        chunked(&[
            "data: {}\n\n",
            "data: {\"padding\":\"",
            "0123456789",
            "\"}\n\n",
            "data: {}\n\n",
        ])
    })
    .await;

    let mut stream = HttpClient::new(direct(), 16)
        .get_stream(url, "session-1".into(), None, None, headers())
        .await
        .unwrap();

    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.data.as_deref(), Some("{}"));
    // The second event passes 16 bytes before its blank line, so neither it
    // nor the event after it is delivered.
    let rest: Vec<_> = stream.collect().await;
    assert!(
        rest.iter()
            .all(|event| event.as_ref().map_or(true, |event| event.data.is_none())),
        "no event after the oversized one may be delivered, got: {rest:?}"
    );
    server.abort();
}

#[tokio::test]
async fn the_event_limit_applies_per_event() {
    let (url, server) = fixture_with(StatusCode::OK, "text/event-stream", || {
        chunked(&["data: {\"a\":1}\n\n", "data: {\"b\":2}\r\n\r\n"])
    })
    .await;

    // Each event fits in 16 bytes with its line endings; the two together do
    // not.
    let stream = HttpClient::new(direct(), 16)
        .get_stream(url, "session-1".into(), None, None, headers())
        .await
        .unwrap();

    let data: Vec<_> = stream
        .map(|event| event.unwrap().data.unwrap_or_default())
        .collect()
        .await;
    assert_eq!(data, vec![r#"{"a":1}"#, r#"{"b":2}"#]);
    server.abort();
}

/// A server whose `/mcp` answers `307` with `location`, and whose `/moved`
/// answers with an empty JSON-RPC result.
///
/// Without a `location`, `/mcp` redirects to `/moved`.
async fn redirecting(location: Option<Arc<str>>) -> (Arc<str>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url: Arc<str> = format!("http://{address}/mcp").into();
    let location: Arc<str> = location.unwrap_or_else(|| format!("http://{address}/moved").into());

    let router = Router::new()
        .route(
            "/mcp",
            any(move || {
                let location = location.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::TEMPORARY_REDIRECT)
                        .header("location", location.as_ref())
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        )
        .route(
            "/moved",
            any(|| async {
                Response::builder()
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#))
                    .unwrap()
            }),
        );
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    (url, task)
}

// Serial with the test that sets `HTTP_PROXY`, which `remote` reads.
#[tokio::test]
#[serial(env_vars)]
async fn a_redirect_within_the_origin_is_followed() {
    let (url, server) = redirecting(None).await;

    let result = HttpClient::remote()
        .unwrap()
        .post_message(url, list_tools(), Some("session-1".into()), None, headers())
        .await
        .unwrap();

    let StreamableHttpPostResponse::Json(message, _) = result else {
        panic!("expected JSON response")
    };
    assert_eq!(
        serde_json::to_value(message).unwrap(),
        json!({"jsonrpc":"2.0","id":1,"result":{}})
    );
    server.abort();
}

#[tokio::test]
#[serial(env_vars)]
async fn a_redirect_to_another_origin_fails() {
    let hits = Arc::new(AtomicUsize::new(0));
    let (target, target_server) = fixture_with(StatusCode::OK, "application/json", {
        let hits = hits.clone();
        move || {
            hits.fetch_add(1, Ordering::SeqCst);
            Body::from(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
        }
    })
    .await;
    let (url, server) = redirecting(Some(target.clone())).await;

    let result = HttpClient::remote()
        .unwrap()
        .post_message(
            url.clone(),
            list_tools(),
            Some("session-1".into()),
            None,
            headers(),
        )
        .await;

    let Err(StreamableHttpError::Client(error)) = result else {
        panic!("expected a redirect error, got: {result:?}");
    };
    assert!(
        error.is_redirect(),
        "expected a redirect error, got: {error}"
    );
    // Another port is another origin, so the request never reaches it.
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    server.abort();
    target_server.abort();
}

#[test]
fn caller_headers_cannot_override_the_session() {
    let request = Client::new().get("http://127.0.0.1/mcp");
    let headers = HashMap::from([(
        HeaderName::from_static("mcp-session-id"),
        HeaderValue::from_static("wrong-session"),
    )]);
    let result = request_headers(request, Some("session-1"), None, headers);
    assert!(
        matches!(result, Err(StreamableHttpError::ReservedHeaderConflict(name)) if name == "mcp-session-id")
    );
}

#[tokio::test]
async fn unexpected_content_type_is_rejected() {
    let (url, server) = fixture(StatusCode::OK, "text/html", "not MCP").await;
    let result = HttpClient::loopback()
        .unwrap()
        .get_stream(url, "session-1".into(), None, None, headers())
        .await;
    assert!(
        matches!(result, Err(StreamableHttpError::UnexpectedContentType(Some(value))) if value == "text/html")
    );
    server.abort();
}
