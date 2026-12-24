//! Appium's `WebDriver` HTTP API, abstracted behind [`Appium`] for testing.

use std::time::Duration;

use serde_json::{Value, json};

/// Base URL where the local Appium server listens.
const BASE_URL: &str = "http://127.0.0.1:4723";

/// Maximum duration for a single Appium request.
///
/// Session creation launches `WebDriverAgent` on the simulator, which can take
/// several minutes on a cold boot.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// Timeout for readiness probes against `/status`.
///
/// A hanging connection is treated as not ready so startup polling retries.
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Delete,
}

/// Client for Appium's `WebDriver` API, returning the response `value` field.
pub(crate) trait Appium {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String>;

    /// Returns `true` if the Appium server responds with a 2xx status on
    /// `/status`.
    async fn is_ready(&self) -> bool {
        self.call(Method::Get, "/status", None).await.is_ok()
    }

    /// Executes `script` (a JavaScript function body) in the page of `session`.
    async fn execute(&self, session: &str, script: &str, args: Value) -> Result<Value, String> {
        let body = json!({ "script": script, "args": args });
        self.call(
            Method::Post,
            &format!("/session/{session}/execute/sync"),
            Some(body),
        )
        .await
    }

    /// Executes the Appium `mobile: <name>` extension command with `args`.
    async fn execute_mobile(
        &self,
        session: &str,
        name: &str,
        args: Value,
    ) -> Result<Value, String> {
        self.execute(session, &format!("mobile: {name}"), json!([args]))
            .await
    }
}

/// HTTP client talking to the local Appium server.
pub(crate) struct HttpClient {
    client: reqwest::Client,
}

impl HttpClient {
    pub(crate) fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

impl Appium for HttpClient {
    async fn is_ready(&self) -> bool {
        self.client
            .get(format!("{BASE_URL}/status"))
            .timeout(STATUS_TIMEOUT)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = format!("{BASE_URL}{path}");
        let request = match method {
            Method::Get => self.client.get(&url),
            Method::Post => self.client.post(&url).json(&body.unwrap_or(json!({}))),
            Method::Delete => self.client.delete(&url),
        };
        let response = request
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Appium request to {path} failed: {e}"))?;
        let status = response.status();
        let answer: Value = response
            .json()
            .await
            .map_err(|e| format!("Appium returned non-JSON response for {path}: {e}"))?;
        let value = answer.get("value").cloned().unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(value);
        }

        Err(format!(
            "Appium rejected {path} ({status}): {}",
            value["message"].as_str().unwrap_or("no message")
        ))
    }
}
