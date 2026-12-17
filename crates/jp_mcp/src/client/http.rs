//! Streamable HTTP transport for MCP servers reached at a URL.
//!
//! [`HttpClient`] implements rmcp's [`StreamableHttpClient`].
//! MCP session handling, cancellation, and SSE resumption belong to rmcp's
//! transport worker; this adapter sends HTTP requests and decodes responses.
//!
//! A JSON response body and a single server-sent event are each limited to
//! [`MAX_MESSAGE_BYTES`], so a server that never ends a response cannot exhaust
//! memory.

use std::{collections::HashMap, future, sync::Arc};

use futures::{StreamExt as _, stream::BoxStream};
use reqwest::{
    Client, Error, RequestBuilder, Response, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue},
    redirect::{Action, Attempt, Policy},
};
use rmcp::{
    model::{ClientJsonRpcMessage, ServerJsonRpcMessage},
    transport::streamable_http_client::{
        StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse,
    },
};
use sse_stream::{Error as SseError, Sse, SseStream};
use tracing::warn;

/// Maximum size of a JSON response body, and of one server-sent event.
pub(crate) const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// HTTP client for one MCP server connection.
#[derive(Clone)]
pub(crate) struct HttpClient {
    client: Client,
    max_message_bytes: usize,
}

impl HttpClient {
    /// Construct a client for JP's own loopback endpoint.
    ///
    /// The connection is never routed through an environment proxy and never
    /// follows a redirect to another host.
    pub(crate) fn loopback() -> Result<Self, Error> {
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .build()?;

        Ok(Self::new(client, MAX_MESSAGE_BYTES))
    }

    /// Construct a client for a remote MCP server.
    ///
    /// Honors the `HTTPS_PROXY`, `HTTP_PROXY`, and `NO_PROXY` environment
    /// variables.
    /// Follows a redirect only to the same scheme, host, and port: a redirect
    /// anywhere else fails the request, so tool arguments and the session id
    /// never leave the configured endpoint.
    pub(crate) fn remote() -> Result<Self, Error> {
        let client = Client::builder()
            .redirect(Policy::custom(same_origin_redirects))
            .build()?;

        Ok(Self::new(client, MAX_MESSAGE_BYTES))
    }

    const fn new(client: Client, max_message_bytes: usize) -> Self {
        Self {
            client,
            max_message_bytes,
        }
    }
}

/// Maximum number of redirects [`HttpClient::remote`] follows for one request.
const MAX_REDIRECTS: usize = 10;

/// Follow a redirect that stays on the origin of the first request.
fn same_origin_redirects(attempt: Attempt<'_>) -> Action {
    let Some(first) = attempt.previous().first() else {
        return attempt.follow();
    };

    let next = attempt.url();
    let same_origin = next.scheme() == first.scheme()
        && next.host_str() == first.host_str()
        && next.port_or_known_default() == first.port_or_known_default();

    if !same_origin {
        let error = format!("redirect from {first} to another origin, {next}");
        return attempt.error(error);
    }
    if attempt.previous().len() > MAX_REDIRECTS {
        return attempt.error(format!("more than {MAX_REDIRECTS} redirects"));
    }

    attempt.follow()
}

fn request_headers(
    mut request: RequestBuilder,
    session: Option<&str>,
    auth: Option<String>,
    headers: HashMap<HeaderName, HeaderValue>,
) -> Result<RequestBuilder, StreamableHttpError<Error>> {
    for (name, value) in headers {
        if matches!(
            name.as_str(),
            "accept"
                | "content-type"
                | "mcp-session-id"
                | "last-event-id"
                | "authorization"
                | "host"
        ) {
            return Err(StreamableHttpError::ReservedHeaderConflict(
                name.to_string(),
            ));
        }
        request = request.header(name, value);
    }
    if let Some(session) = session {
        request = request.header("mcp-session-id", session);
    }
    if let Some(auth) = auth {
        request = request.bearer_auth(auth);
    }
    Ok(request)
}

fn content_type(response: &Response) -> Result<&str, StreamableHttpError<Error>> {
    let value = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    value
        .map(|value| value.split(';').next().unwrap_or(value).trim())
        .ok_or(StreamableHttpError::UnexpectedContentType(None))
}

/// Read a JSON message from `response`, failing once the body exceeds `limit`
/// bytes.
///
/// A declared `Content-Length` over the limit fails before any of the body is
/// read.
async fn json_message(
    response: Response,
    limit: usize,
) -> Result<ServerJsonRpcMessage, StreamableHttpError<Error>> {
    let too_large = || {
        StreamableHttpError::UnexpectedServerResponse(
            format!("response body exceeds {limit} bytes").into(),
        )
    };

    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(too_large());
    }

    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(StreamableHttpError::Client)?;
        if body.len() + chunk.len() > limit {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }

    serde_json::from_slice(&body).map_err(StreamableHttpError::Deserialize)
}

/// Decode `response` as server-sent events, ending the stream when one event
/// exceeds `limit` bytes.
///
/// rmcp reports the ended stream like any other dropped connection.
fn event_stream(response: Response, limit: usize) -> BoxStream<'static, Result<Sse, SseError>> {
    let bytes = response
        .bytes_stream()
        .scan(EventSize::default(), move |size, chunk| {
            let admitted = match &chunk {
                Ok(bytes) => size.admit(bytes, limit),
                Err(_) => true,
            };
            if !admitted {
                warn!(
                    limit,
                    "MCP server sent an oversized event; closing the stream."
                );
            }

            future::ready(admitted.then_some(chunk))
        });

    SseStream::from_bytes_stream(bytes).boxed()
}

/// Size of the server-sent event being received.
///
/// An event ends at a blank line.
#[derive(Default)]
struct EventSize {
    bytes: usize,
    after_newline: bool,
}

impl EventSize {
    /// Count `chunk` against the current event, returning `false` once the
    /// event exceeds `limit` bytes.
    fn admit(&mut self, chunk: &[u8], limit: usize) -> bool {
        for &byte in chunk {
            match byte {
                // `\r\n` line endings: the `\n` decides.
                b'\r' => {}
                b'\n' if self.after_newline => {
                    self.bytes = 0;
                    self.after_newline = false;
                    continue;
                }
                b'\n' => self.after_newline = true,
                _ => self.after_newline = false,
            }

            self.bytes += 1;
            if self.bytes > limit {
                return false;
            }
        }

        true
    }
}

impl StreamableHttpClient for HttpClient {
    type Error = Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Error>> {
        let request = self
            .client
            .post(uri.as_ref())
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&message);
        let response =
            request_headers(request, session_id.as_deref(), auth_header, custom_headers)?
                .send()
                .await
                .map_err(StreamableHttpError::Client)?;
        if response.status() == StatusCode::NOT_FOUND && session_id.is_some() {
            return Err(StreamableHttpError::SessionExpired);
        }
        let response = response
            .error_for_status()
            .map_err(StreamableHttpError::Client)?;
        if matches!(
            response.status(),
            StatusCode::ACCEPTED | StatusCode::NO_CONTENT
        ) {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        let session = response
            .headers()
            .get("mcp-session-id")
            .map(|value| value.to_str().map(str::to_owned))
            .transpose()
            .map_err(|_| {
                StreamableHttpError::UnexpectedServerResponse("invalid MCP session header".into())
            })?;
        match content_type(&response)? {
            "application/json" => Ok(StreamableHttpPostResponse::Json(
                json_message(response, self.max_message_bytes).await?,
                session,
            )),
            "text/event-stream" => Ok(StreamableHttpPostResponse::Sse(
                event_stream(response, self.max_message_bytes),
                session,
            )),
            other => Err(StreamableHttpError::UnexpectedContentType(Some(
                other.into(),
            ))),
        }
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), StreamableHttpError<Error>> {
        let request = self.client.delete(uri.as_ref());
        let response = request_headers(request, Some(&session_id), auth_header, custom_headers)?
            .send()
            .await
            .map_err(StreamableHttpError::Client)?;
        if response.status() == StatusCode::METHOD_NOT_ALLOWED {
            return Err(StreamableHttpError::ServerDoesNotSupportDeleteSession);
        }
        response
            .error_for_status()
            .map_err(StreamableHttpError::Client)?;
        Ok(())
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, StreamableHttpError<Error>> {
        let mut request = self
            .client
            .get(uri.as_ref())
            .header(ACCEPT, "text/event-stream");
        if let Some(id) = last_event_id {
            request = request.header("last-event-id", id);
        }
        let response = request_headers(request, Some(&session_id), auth_header, custom_headers)?
            .send()
            .await
            .map_err(StreamableHttpError::Client)?;
        match response.status() {
            StatusCode::METHOD_NOT_ALLOWED => {
                return Err(StreamableHttpError::ServerDoesNotSupportSse);
            }
            StatusCode::NOT_FOUND => return Err(StreamableHttpError::SessionExpired),
            _ => {}
        }
        let response = response
            .error_for_status()
            .map_err(StreamableHttpError::Client)?;
        if content_type(&response)? != "text/event-stream" {
            return Err(StreamableHttpError::UnexpectedContentType(Some(
                content_type(&response)?.into(),
            )));
        }
        Ok(event_stream(response, self.max_message_bytes))
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
