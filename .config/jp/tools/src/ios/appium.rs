//! Appium's `WebDriver` API over HTTP, behind [`Appium`] so the tools can be
//! tested without a server.

use std::time::Duration;

use serde_json::{Value, json};

/// Where Appium listens.
const BASE: &str = "http://127.0.0.1:4723";

/// How long one request may take: creating a session launches `WebDriverAgent`
/// on the simulator, which can take minutes on a first boot.
const TIMEOUT: Duration = Duration::from_secs(300);

/// How long asking whether Appium answers may take: a server that holds a
/// connection without answering is no Appium to use, and the wait for one to
/// start polls again.
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Delete,
}

/// A `WebDriver` server: one request, answering the `value` of the response, or
/// the error it reported.
pub(crate) trait Appium {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String>;

    /// Whether the server answers at all.
    async fn answers(&self) -> bool {
        self.call(Method::Get, "/status", None).await.is_ok()
    }

    /// Run `script`, a function body, in the page of `session`.
    async fn execute(&self, session: &str, script: &str, args: Value) -> Result<Value, String> {
        let body = json!({ "script": script, "args": args });
        self.call(
            Method::Post,
            &format!("/session/{session}/execute/sync"),
            Some(body),
        )
        .await
    }

    /// Run the Appium extension `mobile: <name>` with `args`.
    async fn mobile(&self, session: &str, name: &str, args: Value) -> Result<Value, String> {
        self.execute(session, &format!("mobile: {name}"), json!([args]))
            .await
    }
}

/// The Appium server on this machine.
pub(crate) struct Http {
    client: reqwest::Client,
}

impl Http {
    pub(crate) fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

impl Appium for Http {
    async fn answers(&self) -> bool {
        self.client
            .get(format!("{BASE}/status"))
            .timeout(STATUS_TIMEOUT)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = format!("{BASE}{path}");
        let request = match method {
            Method::Get => self.client.get(&url),
            Method::Post => self.client.post(&url).json(&body.unwrap_or(json!({}))),
            Method::Delete => self.client.delete(&url),
        };
        let response = request
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Appium didn't answer {path}: {e}"))?;
        let status = response.status();
        let answer: Value = response
            .json()
            .await
            .map_err(|e| format!("Appium answered {path} with something other than JSON: {e}"))?;
        let value = answer.get("value").cloned().unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(value);
        }

        Err(format!(
            "Appium refused {path} ({status}): {}",
            value["message"].as_str().unwrap_or("no message")
        ))
    }
}
