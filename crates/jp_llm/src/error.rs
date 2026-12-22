use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_anthropic::errors::AnthropicError;
use chrono::{DateTime, Utc};
use jp_config::model::{id::ProviderId, parameters::ServiceTier};
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::provider::anthropic::acp::Error as AnthropicAcpError;

pub(crate) type Result<T> = std::result::Result<T, Error>;

/// A provider-agnostic streaming error.
#[derive(Debug)]
pub struct StreamError {
    /// The kind of streaming error.
    pub kind: StreamErrorKind,

    /// Whether and when the request can be retried.
    ///
    /// If `Some`, the request can be retried after the specified duration.
    /// If `None`, the caller should use exponential backoff or not retry.
    pub retry_after: Option<Duration>,

    /// When an exhausted quota resets, if the provider reported it.
    ///
    /// Distinct from [`retry_after`]: a quota cooldown spans a rolling usage
    /// window measured in hours, which no backoff schedule should try to wait
    /// out.
    ///
    /// [`retry_after`]: Self::retry_after
    pub quota_reset: Option<DateTime<Utc>>,

    /// What an exhausted quota applies to: the whole account (`"account"`) or a
    /// model family (`"opus"`, `"sonnet"`).
    ///
    /// `None` when the provider gave no scope, which the caller treats as
    /// account-wide.
    pub quota_scope: Option<String>,

    /// How many of the exhausted limit's usage windows the provider reported as
    /// spent.
    ///
    /// A subscription limit reports a short window and a long one.
    /// A reset credit reopens one of them, so a request stays refused while
    /// more than one is spent.
    ///
    /// `0` when the provider reported no window state at all.
    pub quota_spent_windows: usize,

    /// Human-readable error message.
    message: String,

    /// The underlying source of the error.
    ///
    /// This is kept for logging and display purposes, but callers should make
    /// decisions based on `kind` and `retry_after`, not the source.
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl StreamError {
    /// Create a new stream error.
    #[must_use]
    pub fn new(kind: StreamErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            retry_after: None,
            quota_reset: None,
            quota_scope: None,
            quota_spent_windows: 0,
            source: None,
        }
    }

    /// Create a timeout error.
    #[must_use]
    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::Timeout, message)
    }

    /// Create a connection error.
    #[must_use]
    pub fn connect(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::Connect, message)
    }

    /// Create a rate limit error.
    #[must_use]
    pub fn rate_limit(retry_after: Option<Duration>) -> Self {
        Self {
            retry_after,
            ..Self::new(StreamErrorKind::RateLimit, "Rate limited")
        }
    }

    /// Create a subscription-window exhaustion error.
    ///
    /// `reset` is the provider-reported reset instant, when it gave one;
    /// `scope` names what is exhausted (the whole account, or a model family).
    #[must_use]
    pub fn subscription_exhausted(
        message: impl Into<String>,
        reset: Option<DateTime<Utc>>,
        scope: Option<String>,
    ) -> Self {
        Self {
            quota_reset: reset,
            quota_scope: scope,
            ..Self::new(StreamErrorKind::SubscriptionExhausted, message)
        }
    }

    /// Request a fresh query after the provider has advanced its credential
    /// chain.
    ///
    /// The provider must have recorded the change before emitting this error.
    /// Callers rebuild from committed history without consuming a transient
    /// retry attempt.
    /// The original failure remains available as the source.
    #[must_use]
    pub fn with_credential_change(self) -> Self {
        Self::new(StreamErrorKind::CredentialChanged, self.to_string()).with_source(self)
    }

    /// Create a transient error.
    #[must_use]
    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::Transient, message)
    }

    /// Create a context-window-exceeded error.
    #[must_use]
    pub fn context_window_exceeded(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::ContextWindowExceeded, message)
    }

    /// Create an unknown-model error.
    #[must_use]
    pub fn unknown_model(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::UnknownModel, message)
    }

    /// Create an output-limit error.
    #[must_use]
    pub fn output_limit(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::OutputLimit, message)
    }

    /// Create an error for an unusable response to a request that is worth
    /// sending again.
    #[must_use]
    pub fn unusable_response(message: impl Into<String>) -> Self {
        Self::new(
            StreamErrorKind::UnusableResponse { retryable: true },
            message,
        )
    }

    /// Returns the human-readable error message (without the source chain).
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Create an error from another error type.
    #[must_use]
    pub fn other(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::Other, message)
    }

    /// Set the `retry_after` duration.
    #[must_use]
    pub fn with_retry_after(mut self, duration: Duration) -> Self {
        self.retry_after = Some(duration);
        self
    }

    /// Append a paragraph of guidance to the message.
    ///
    /// For advice the shared classifier cannot know, such as which setting to
    /// change or where a provider keeps its billing page.
    /// The message is what a caller reads once retries are exhausted, so a hint
    /// lands at the point the reader can act on it.
    #[must_use]
    pub fn with_hint(mut self, hint: impl fmt::Display) -> Self {
        self.message = format!("{}\n\n{hint}", self.message);
        self
    }

    /// Set the source error.
    #[must_use]
    pub fn with_source(
        mut self,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Returns whether this error is likely retryable.
    ///
    /// Uncategorized errors ([`StreamErrorKind::Other`]) are additionally
    /// sniffed for transient network failure patterns (see
    /// `looks_like_transient_network_error`).
    /// Proxies and gateways sitting between us and the provider report upstream
    /// failures in bodies that don't match any provider's error envelope, so
    /// they end up classified as `Other` even though retrying usually succeeds.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        // A spent or refused credential is never retryable in place: the
        // same credential would fail the same way. It is retryable by
        // switching credentials, which is a different decision (see
        // `needs_credential_switch`).
        if self.needs_credential_switch() {
            return false;
        }

        matches!(
            self.kind,
            StreamErrorKind::Timeout
                | StreamErrorKind::Connect
                | StreamErrorKind::RateLimit
                | StreamErrorKind::Transient
                | StreamErrorKind::CredentialChanged
                | StreamErrorKind::UnusableResponse { retryable: true }
        ) || self.retry_after.is_some()
            || (self.kind == StreamErrorKind::Other
                && looks_like_transient_network_error(&self.message))
    }

    /// Whether the credential that produced this error is out of quota, so the
    /// request can only succeed under a different credential.
    ///
    /// Covers both a subscription usage window and a per-token account's
    /// billing limit.
    #[must_use]
    pub fn is_exhausted(&self) -> bool {
        matches!(
            self.kind,
            StreamErrorKind::InsufficientQuota | StreamErrorKind::SubscriptionExhausted
        )
    }

    /// Whether the provider refused the credential itself, so it needs
    /// re-authorizing before it can be used again.
    #[must_use]
    pub fn is_auth_rejected(&self) -> bool {
        self.kind == StreamErrorKind::AuthRejected
    }

    /// Whether the request can only proceed under a different credential,
    /// because this one is spent or refused.
    #[must_use]
    pub fn needs_credential_switch(&self) -> bool {
        self.is_exhausted() || self.is_auth_rejected()
    }

    /// Create a credential-rejection error.
    #[must_use]
    pub fn auth_rejected(message: impl Into<String>) -> Self {
        Self::new(StreamErrorKind::AuthRejected, message)
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;

        // Providers commonly build the message out of the source's own
        // rendering (`StreamError::other(err.to_string()).with_source(err)`),
        // which would otherwise print the same sentence twice.
        if let Some(ref source) = self.source {
            let source = source.to_string();
            if !self.message.contains(&source) {
                write!(f, ": {source}")?;
            }
        }

        Ok(())
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn std::error::Error + 'static))
    }
}

/// Canonical classifier for [`reqwest::Error`].
///
/// Provider-specific `From` impls should delegate to this when they encounter
/// an inner [`reqwest::Error`], rather than re-implementing the classification
/// logic.
impl From<reqwest::Error> for StreamError {
    fn from(err: reqwest::Error) -> Self {
        let err = redact_url(err);
        if err.is_timeout() {
            StreamError::timeout(err.to_string()).with_source(err)
        } else if err.is_connect() {
            StreamError::connect(err.to_string()).with_source(err)
        } else if err.status().is_some_and(|s| s == 429) {
            StreamError::rate_limit(None).with_source(err)
        } else if err
            .status()
            .is_some_and(|s| matches!(s.as_u16(), 408 | 409 | _ if s.as_u16() >= 500))
            || err.is_body()
            || err.is_decode()
        {
            StreamError::transient(err.to_string()).with_source(err)
        } else if err.status().is_none() {
            // No HTTP status means the request never produced a response: a
            // transport-level failure (connection reset, dropped mid-body, a
            // DNS hiccup while the network comes back after the machine wakes
            // from sleep). Retrying may succeed once connectivity returns; a
            // genuinely unreachable endpoint just exhausts the bounded retry
            // budget and surfaces a clear error.
            StreamError::transient(err.to_string()).with_source(err)
        } else {
            StreamError::other(err.to_string()).with_source(err)
        }
    }
}

/// Strip the query string and fragment from the URL attached to a
/// [`reqwest::Error`].
///
/// Some APIs accept credentials as query parameters, and `reqwest::Error`'s
/// `Display` implementation prints the full URL.
/// Preserving the scheme, host, and path keeps the failing endpoint in the
/// error message without leaking secrets.
fn redact_url(mut err: reqwest::Error) -> reqwest::Error {
    if let Some(url) = err.url_mut() {
        url.set_query(None);
        url.set_fragment(None);
    }

    err
}

impl StreamError {
    /// Classify a [`reqwest_eventsource::Error`] into a [`StreamError`].
    ///
    /// This is async because [`InvalidStatusCode`] carries a
    /// [`reqwest::Response`] whose body must be read to extract the actual API
    /// error message.
    /// Without reading the body, errors like HTTP 400 would just say "HTTP 400
    /// Bad Request" with no indication of what went wrong.
    ///
    /// Provider-specific error handlers should call this rather than
    /// re-implementing the classification logic.
    ///
    /// [`InvalidStatusCode`]: reqwest_eventsource::Error::InvalidStatusCode
    pub(crate) async fn from_eventsource(err: reqwest_eventsource::Error) -> Self {
        use reqwest_eventsource::Error;

        match err {
            Error::Transport(error) => Self::from(error),
            Error::InvalidStatusCode(status, response) => {
                let headers = response.headers().clone();
                let body = response.text().await.unwrap_or_default();

                Self::from_http(status, &headers, &body)
            }
            // A stream that "ended" without our having seen a terminal event
            // is the disconnect case (the connection dropped mid-response).
            // Treat it as transient so the retry layer rebuilds the stream.
            error @ Error::StreamEnded => Self::transient(error.to_string()).with_source(error),
            error @ (Error::Utf8(_)
            | Error::Parser(_)
            | Error::InvalidContentType(_, _)
            | Error::InvalidLastEventId(_)) => Self::other(error.to_string()).with_source(error),
        }
    }

    /// Classify a non-success HTTP response into a [`StreamError`].
    ///
    /// Takes the parts rather than the response, so a provider that reads the
    /// body itself reaches the same classification as one that hands over a
    /// `reqwest_eventsource::Error`.
    pub(crate) fn from_http(
        status: reqwest::StatusCode,
        headers: &reqwest::header::HeaderMap,
        body: &str,
    ) -> Self {
        {
            {
                let api_msg = extract_api_error_body(body);
                let display = api_msg.as_deref().map_or_else(
                    || format!("HTTP {status}"),
                    |msg| format!("{msg} (HTTP {status})"),
                );

                if !body.is_empty() {
                    tracing::error!(
                        status = %status,
                        body = %body,
                        "API error response"
                    );
                }

                let retry_after = extract_retry_after(headers);
                let code = status.as_u16();

                // A 429 is an authoritative rate-limit signal, so only a marker
                // naming billing outright outranks it. The vaguer quota wording
                // is also how several providers phrase the rate limit itself,
                // and reading one as fatal ends the turn instead of waiting out
                // a bucket that refills seconds later.
                let out_of_quota = if code == 429 {
                    looks_like_billing_exhaustion(body)
                } else {
                    looks_like_quota_error(body)
                };

                if out_of_quota {
                    return Self::new(StreamErrorKind::InsufficientQuota, display);
                }

                if looks_like_unknown_model(code, body) {
                    return Self::unknown_model(display);
                }

                // An oversized prompt is the same size on the next attempt, so
                // it is classified before the retry heuristics below. A 429 is
                // exempt: it is an authoritative rate-limit signal, and
                // token-per-minute limits are phrased close enough to a window
                // overflow that the text check would misread them as fatal.
                if code != 429 && looks_like_context_window_error(body) {
                    return Self::context_window_exceeded(display);
                }

                // Non-standard `x-should-retry` header overrides
                // status-code heuristics.
                let retryable = match header_str(headers, "x-should-retry") {
                    Some("true") => true,
                    Some("false") => false,
                    // Timeout, conflict, rate limit, and any server error.
                    // Written as two checks rather than one `matches!`: a guard
                    // attaches to the whole or-pattern, so `408 | 409 | 429 | _
                    // if code >= 500` silently reduces to `code >= 500`.
                    _ => matches!(code, 408 | 409 | 429) || code >= 500,
                };

                if !retryable {
                    Self::other(display)
                } else if code == 429 {
                    Self::rate_limit(retry_after)
                } else {
                    let err = Self::transient(display);
                    match retry_after {
                        Some(d) => err.with_retry_after(d),
                        None => err,
                    }
                }
            }
        }
    }
}

/// Try to extract a human-readable error message from a JSON error response
/// body.
///
/// Three envelope shapes are recognized, in priority order:
///
/// - Nested: `{"error": {"message": "..."}}`, used by OpenAI, Anthropic, and
///   Google.
/// - Flat: `{"message": "...", "type": "...", "code": "..."}`, used by
///   Cerebras.
/// - Detail: `{"detail": "..."}`, used by FastAPI servers (such as a gateway in
///   front of vLLM).
///   Non-string `detail` values, such as FastAPI validation error arrays, are
///   ignored.
fn extract_api_error_body(body: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(body).ok()?;

    let nested = parsed.get("error").and_then(|e| e.get("message"));
    let flat = parsed.get("message");
    let detail = parsed.get("detail");

    nested
        .or(flat)
        .or(detail)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// The kind of streaming error.
///
/// This abstraction allows the resilience layer to make retry decisions without
/// knowing the specific provider implementation details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamErrorKind {
    /// The provider advanced to a different credential; rebuild the request.
    CredentialChanged,

    /// Request timed out.
    Timeout,

    /// Failed to establish connection.
    Connect,

    /// Rate limited by the provider.
    RateLimit,

    /// Transient error (server error, temporary failure).
    /// These are typically safe to retry.
    Transient,

    /// The API key's quota has been exhausted.
    /// This is not retryable — the user needs to top up or change plans.
    InsufficientQuota,

    /// A subscription account's rolling usage window is exhausted.
    ///
    /// Not retryable in place (the window is measured in hours), but the
    /// request can proceed under the next credential in the chain.
    SubscriptionExhausted,

    /// The provider refused the credential itself (`401`/`403`).
    ///
    /// Retrying cannot help: the credential needs to be re-authorized, and the
    /// request can only proceed under a different one.
    AuthRejected,

    /// The request is larger than the model's context window.
    /// This is not retryable — the request has to shrink, or move to a model
    /// with a larger window.
    ContextWindowExceeded,

    /// The response exceeded the configured output byte ceiling.
    /// This is not retryable because a retry regenerates the same runaway.
    OutputLimit,

    /// The provider could not finish within its output-token limit.
    /// Distinct from the Host's output-byte ceiling.
    MaxOutputTokens,

    /// The provider does not serve the requested model.
    /// This is not retryable: the request has to name a different model.
    UnknownModel,

    /// The provider rejected its own response after streaming some of it, for
    /// example because the response did not match the requested schema.
    ///
    /// The whole response must be discarded, including content that already
    /// streamed.
    /// The request is valid, so sending it again can succeed, but each attempt
    /// is billed: retry at most [`MAX_UNUSABLE_RESPONSE_RETRIES`] times.
    ///
    /// [`MAX_UNUSABLE_RESPONSE_RETRIES`]: crate::retry::MAX_UNUSABLE_RESPONSE_RETRIES
    UnusableResponse {
        /// Whether to send the request again.
        ///
        /// `false` when the provider already made further attempts of its own.
        retryable: bool,
    },

    /// Other errors that are not categorized.
    /// These may or may not be retryable depending on the specific error.
    Other,
}

impl StreamErrorKind {
    /// Returns the error kind as a string.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Timeout => "Timeout",
            Self::Connect => "Connection error",
            Self::RateLimit => "Rate limited",
            Self::Transient => "Server error",
            Self::CredentialChanged => "Credential changed",
            Self::InsufficientQuota => "Insufficient API quota",
            Self::SubscriptionExhausted => "Subscription limit reached",
            Self::AuthRejected => "Authentication rejected",
            Self::ContextWindowExceeded => "Context window exceeded",
            Self::OutputLimit => "Output limit exceeded",
            Self::MaxOutputTokens => "Output token limit exceeded",
            Self::UnknownModel => "Unknown model",
            Self::UnusableResponse { .. } => "Unusable response",
            Self::Other => "Stream Error",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Streaming error with provider-agnostic classification.
    #[error(transparent)]
    Stream(#[from] StreamError),

    #[error("OpenRouter error: {0}")]
    OpenRouter(#[from] jp_openrouter::Error),

    #[error("Conversation error: {0}")]
    Conversation(#[from] jp_conversation::Error),

    #[error("Config error: {0}")]
    Config(#[from] jp_config::Error),

    #[error("Missing environment variable: {0}")]
    MissingEnv(String),

    #[error("Invalid URL: {0}")]
    Url(#[from] url::ParseError),

    #[error("Invalid response received: {0}")]
    InvalidResponse(String),

    #[error("OpenAI client error: {0}")]
    OpenaiClient(#[from] openai_responses::CreateError),

    #[error("OpenAI event error: {0}")]
    OpenaiEvent(Box<reqwest_eventsource::Error>),

    #[error("OpenAI response error: {0:?}")]
    OpenaiResponse(openai_responses::types::response::Error),

    #[error("OpenAI status code error: {:?} - {}", .status_code, .response)]
    OpenaiStatusCode {
        status_code: reqwest::StatusCode,
        response: String,
    },

    #[error("Gemini error: {0}")]
    Gemini(gemini_client_rs::GeminiError),

    #[error("Ollama error: {0}")]
    Ollama(#[from] ollama_rs::error::OllamaError),

    #[error("Unknown model: {0}")]
    UnknownModel(String),

    /// A configured service tier the provider sells no equivalent of.
    ///
    /// Refused rather than dropped: the tier decides what the request costs, so
    /// substituting the nearest one silently changes the bill.
    #[error("The `{provider}` provider has no `{tier}` service tier")]
    UnsupportedServiceTier {
        provider: ProviderId,
        tier: ServiceTier,
    },

    /// The provider always constrains structured output to closed objects, and
    /// the schema has an object that closing would change.
    ///
    /// Refused rather than closed: a free-form object would only ever come back
    /// as `{}`, and a map type would lose its extra keys.
    #[error(
        "The `{provider}` provider cannot constrain structured output to this schema: it contains \
         an object with no declared properties, or one that allows additional properties"
    )]
    UnsupportedOutputSchema { provider: ProviderId },

    #[error("Invalid JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Request error: {0}")]
    Request(#[source] reqwest::Error),

    /// The Claude Code subscription flow failed its compatibility checks.
    #[error(transparent)]
    AnthropicAcp(#[from] AnthropicAcpError),

    #[error("Anthropic error: {0}")]
    Anthropic(#[from] AnthropicError),

    #[error("Anthropic request builder error: {0}")]
    AnthropicRequestBuilder(#[from] async_anthropic::types::CreateMessagesRequestBuilderError),

    #[error("request rate limited (retry after {} seconds)", retry_after.unwrap_or_default().as_secs())]
    RateLimit {
        retry_after: Option<std::time::Duration>,
    },

    #[error("Failed to serialize XML")]
    XmlSerialization(#[from] quick_xml::SeError),

    #[error(transparent)]
    ModelIdConfig(#[from] jp_config::model::id::ModelIdConfigError),

    #[error(transparent)]
    ModelId(#[from] jp_config::model::id::ModelIdError),

    /// The provider's credential chain produced no usable credential.
    #[error(transparent)]
    CredentialChain(crate::provider::anthropic::resolve::ResolveError),

    /// The `OpenAI` credential chain produced no usable credential.
    #[error(transparent)]
    OpenaiCredentialChain(crate::provider::openai::resolve::ResolveError),

    /// The resolved credential cannot serve the requested operation.
    ///
    /// Distinct from a refused credential: the credential is valid, but the
    /// endpoint it authenticates against does not offer what was asked for.
    #[error("{0}")]
    UnsupportedForCredential(String),

    /// An API-key-only provider's chain resolved nothing.
    #[error(transparent)]
    ApiKeyChain(crate::provider::api_key_chain::ChainError),
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Request(redact_url(error))
    }
}

impl From<jp_conversation::StreamError> for Error {
    fn from(error: jp_conversation::StreamError) -> Self {
        Self::Conversation(error.into())
    }
}

impl From<crate::provider::openai::resolve::ResolveError> for Error {
    fn from(error: crate::provider::openai::resolve::ResolveError) -> Self {
        use crate::provider::openai::resolve::ResolveError;

        // A single-entry `["api_key"]` chain surfaces as `MissingEnv`, which
        // names the variable to set.
        match error {
            ResolveError::MissingEnv(var) => Self::MissingEnv(var),
            error => Self::OpenaiCredentialChain(error),
        }
    }
}

impl From<crate::provider::api_key_chain::ChainError> for Error {
    fn from(error: crate::provider::api_key_chain::ChainError) -> Self {
        use crate::provider::api_key_chain::ChainError;

        // A single-entry `["api_key"]` chain surfaces as `MissingEnv`, which
        // names the variable to set.
        match error {
            ChainError::MissingEnv(var) => Self::MissingEnv(var),
            error => Self::ApiKeyChain(error),
        }
    }
}

impl From<crate::provider::anthropic::resolve::ResolveError> for Error {
    fn from(error: crate::provider::anthropic::resolve::ResolveError) -> Self {
        use crate::provider::anthropic::resolve::ResolveError;

        // A single-entry `["api_key"]` chain surfaces as `MissingEnv`, which
        // names the variable to set.
        match error {
            ResolveError::MissingEnv(var) => Self::MissingEnv(var),
            error => Self::CredentialChain(error),
        }
    }
}

/// Heuristic check for quota/billing exhaustion based on error text.
///
/// This catches the common patterns across providers:
///
/// - OpenAI: `"insufficient_quota"`
/// - Anthropic: `"billing_error"`, `"Your credit balance is too low"`
/// - Google: `"RESOURCE_EXHAUSTED"`, `"Quota exceeded"`
/// - OpenRouter: `"insufficient credits"`, `"out of credits"`
///
/// `"quota exceeded"`, `"resource_exhausted"` and `"insufficient quota"` are
/// also how providers word an ordinary rate limit.
/// Where a status code already says the failure is one, reach for
/// [`looks_like_billing_exhaustion`] instead.
pub(crate) fn looks_like_quota_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();

    looks_like_billing_exhaustion(text)
        || lower.contains("quota exceeded")
        || lower.contains("resource_exhausted")
        || lower.contains("insufficient quota")
}

/// The subset of quota markers that name a billing or credit problem outright.
///
/// A drained account and an exhausted rate-limit bucket both arrive as HTTP 429
/// from OpenAI, and only the wording separates them.
/// So every marker here has to be one no provider uses for a bucket that
/// refills on its own: a typed code, or words that name money.
///
/// `"insufficient_quota"` qualifies on the first count, as OpenAI's error code.
/// Its prose spelling does not: without the underscore it is the ambiguous word
/// `quota` with a qualifier in front, which is the shape of a rate limit as
/// readily as of a drained account.
pub(crate) fn looks_like_billing_exhaustion(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();

    lower.contains("insufficient_quota")
        || lower.contains("insufficient credits")
        || lower.contains("out of credits")
        || lower.contains("billing_error")
        || lower.contains("credit balance is too low")
}

/// Heuristic check for a request exceeding the model's context window, based on
/// error text.
///
/// Providers report this as a plain invalid-request error, indistinguishable
/// from any other 400 without reading the message:
///
/// - Anthropic: `"prompt is too long: 531500 tokens > 200000 maximum"`
/// - OpenAI: `"context_length_exceeded"`, `"maximum context length is ..."`
/// - Google: `"The input token count ... exceeds the maximum number of tokens
///   allowed"`
/// - llama.cpp: `"the request exceeds the available context size"`
pub(crate) fn looks_like_context_window_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("context_length_exceeded")
        || lower.contains("context length")
        || lower.contains("context window")
        || lower.contains("context size")
        || lower.contains("prompt is too long")
        || lower.contains("exceeds the maximum number of tokens")
        || lower.contains("too many tokens")
}

/// Check whether an error response indicates an unknown or unavailable model.
///
/// The status code alone is ambiguous: a misconfigured `base_url` path also
/// returns `404` (e.g. `{"detail":"Not Found"}` from the HTTP server), and a
/// `400` can reject a model for other reasons (e.g. unsupported tool calls).
/// Matches both nested (`{"error": {...}}`) and flat JSON error envelopes for:
///
/// - OpenAI: `"code": "model_not_found"`, returned with `404` by the API and
///   with `400` by the subscription endpoint
/// - Cerebras: `"code": "model_archived"`
/// - vLLM (`404` only): `"param": "model"`, or `"type": "NotFoundError"` with a
///   `"does not exist"` message on older servers
/// - A gateway in front of vLLM (`404` only): `{"detail": "unknown model: …"}`
pub(crate) fn looks_like_unknown_model(status: u16, body: &str) -> bool {
    if !matches!(status, 400 | 404) {
        return false;
    }

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };

    let error = parsed
        .get("error")
        .filter(|error| error.is_object())
        .unwrap_or(&parsed);
    let field = |key: &str| error.get(key).and_then(serde_json::Value::as_str);

    if matches!(field("code"), Some("model_not_found" | "model_archived")) {
        return true;
    }

    status == 404
        && (field("param") == Some("model")
            || (field("type") == Some("NotFoundError")
                && field("message").is_some_and(|message| message.contains("does not exist")))
            || field("detail").is_some_and(|detail| detail.starts_with("unknown model:")))
}

/// Heuristic check for transient network/proxy failures based on error text.
///
/// Catches upstream failures reported by proxies and gateways between us and
/// the provider, which don't match any provider's error envelope:
///
/// - `"upstream unreachable"`, `"no healthy upstream"`, `"upstream connect
///   error"` (envoy-style proxies)
/// - `"network is unreachable"`, `"host unreachable"` (transport errors)
pub(crate) fn looks_like_transient_network_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("unreachable") || lower.contains("upstream")
}

/// Extracts a retry-after duration from an error message body.
///
/// Last-resort fallback when response headers don't carry retry timing.
/// Matches common natural-language patterns found in API error responses:
///
/// - `"retry after 30 seconds"`
/// - `"retry-after: 30"`
/// - `"wait 30 seconds"`
/// - `"try again in 5s"` / `"try again in 5.5s"`
/// - `"retryDelay": "34.4s"` (Google Gemini JSON body)
pub(crate) fn extract_retry_from_text(text: &str) -> Option<Duration> {
    let lower = text.to_ascii_lowercase();

    // Scan for patterns and extract the first match.
    for window in lower.split_whitespace().collect::<Vec<_>>().windows(4) {
        // "retry after N second(s)"
        if window[0] == "retry"
            && window[1] == "after"
            && let Some(secs) = parse_secs_token(window[2])
        {
            return Some(Duration::from_secs(secs));
        }
        // "wait N second(s)"
        if window[0] == "wait"
            && let Some(secs) = parse_secs_token(window[1])
        {
            return Some(Duration::from_secs(secs));
        }
        // "try again in Ns" / "try again in N.Ns"
        if window[0] == "try"
            && window[1] == "again"
            && window[2] == "in"
            && let Some(secs) = parse_secs_token(window[3])
        {
            return Some(Duration::from_secs(secs));
        }
    }

    // "retry-after: N" / "retry-after:N"
    if let Some(pos) = lower.find("retry-after:") {
        let after = lower[pos + "retry-after:".len()..].trim_start();
        if let Some(secs) = after
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|s| *s > 0)
        {
            return Some(Duration::from_secs(secs));
        }
    }

    // "retryDelay": "34.4s" (Gemini JSON body)
    if let Some(pos) = lower.find("retrydelay")
        && let Some(duration) = lower[pos..]
            .split('"')
            .filter(|token| token.ends_with('s'))
            .find_map(parse_retry_delay)
    {
        return Some(duration);
    }

    None
}

/// Extracts a retry-after duration from common rate-limit response headers.
///
/// Headers are checked in decreasing order of authority:
///
/// 1. `retry-after-ms` — Non-standard (OpenAI).
///    Millisecond precision.
/// 2. `Retry-After` — RFC 7231.
///    Integer or float seconds (the spec mandates integers, but floats are
///    accepted).
///    HTTP-date values are not supported.
/// 3. `RateLimit` — IETF draft `t=` parameter (delta-seconds).
///    See:
///    <https://datatracker.ietf.org/doc/draft-ietf-httpapi-ratelimit-headers>
/// 4. `x-ratelimit-reset-requests` / `x-ratelimit-reset-tokens` — OpenAI-style
///    Human-duration values (e.g. `6m0s`).
///    Takes the longer of the two if both are present.
/// 5. `x-ratelimit-reset` — Unix timestamp, converted relative to now.
fn extract_retry_after(headers: &HeaderMap) -> Option<Duration> {
    if let Some(d) = header_positive_f64(headers, "retry-after-ms")
        .map(|ms| Duration::from_secs_f64(ms / 1000.0))
    {
        return Some(d);
    }

    if let Some(d) = header_positive_f64(headers, RETRY_AFTER).map(Duration::from_secs_f64) {
        return Some(d);
    }

    // IETF draft: `RateLimit: remaining=0; t=<seconds>`
    if let Some(secs) = headers
        .get("ratelimit")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .map(str::trim)
                .find_map(|p| p.strip_prefix("t="))
        })
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
    {
        return Some(Duration::from_secs(secs));
    }

    // 4. OpenAI: `x-ratelimit-reset-requests` / `x-ratelimit-reset-tokens`
    //    Both use human-duration format (e.g. "1s", "6m0s"). Take the max.
    let requests = header_str(headers, "x-ratelimit-reset-requests").and_then(parse_human_duration);
    let tokens = header_str(headers, "x-ratelimit-reset-tokens").and_then(parse_human_duration);

    if let Some(secs) = requests.into_iter().chain(tokens).max() {
        return Some(Duration::from_secs(secs));
    }

    if let Some(reset_ts) = header_u64(headers, "x-ratelimit-reset") {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if reset_ts > now {
            return Some(Duration::from_secs(reset_ts - now));
        }
    }

    None
}

/// Read a header value as `&str`.
fn header_str(headers: &HeaderMap, name: impl reqwest::header::AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Read a header value as `u64`.
fn header_u64(headers: &HeaderMap, name: impl reqwest::header::AsHeaderName) -> Option<u64> {
    header_str(headers, name).and_then(|s| s.parse().ok())
}

/// Read a header value as a positive, finite `f64`.
fn header_positive_f64(
    headers: &HeaderMap,
    name: impl reqwest::header::AsHeaderName,
) -> Option<f64> {
    header_str(headers, name)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| *v > 0.0 && v.is_finite())
}

/// Parses a human-style duration string into whole seconds.
///
/// Supported units: `h` (hours), `m` (minutes), `s` (seconds), `ms`
/// (milliseconds — rounded up to 1s if non-zero and total is 0).
///
/// Examples: `"1s"` → 1, `"6m0s"` → 360, `"1h30m"` → 5400, `"200ms"` → 1.
///
/// Returns `None` for empty, zero, or unparseable values.
fn parse_human_duration(s: &str) -> Option<u64> {
    let mut total: u64 = 0;
    let mut has_sub_second = false;
    let mut remaining = s.trim();

    while !remaining.is_empty() {
        let num_end = remaining
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(remaining.len());

        if num_end == 0 {
            return None;
        }

        let n: u64 = remaining[..num_end].parse().ok()?;
        remaining = &remaining[num_end..];

        if remaining.starts_with("ms") {
            has_sub_second = n > 0;
            remaining = &remaining[2..];
        } else if remaining.starts_with('h') {
            total += n * 3600;
            remaining = &remaining[1..];
        } else if remaining.starts_with('m') {
            total += n * 60;
            remaining = &remaining[1..];
        } else if remaining.starts_with('s') {
            total += n;
            remaining = &remaining[1..];
        } else {
            return None;
        }
    }

    // Round sub-second durations up to 1s so we don't return 0
    // when the server asked us to wait.
    if total == 0 && has_sub_second {
        total = 1;
    }

    if total > 0 { Some(total) } else { None }
}

/// Parse a `google.protobuf.Duration` JSON value into a delay, rounding up to
/// whole seconds.
///
/// The wire format is decimal seconds with a trailing `s` and up to nine
/// fractional digits: `"7s"`, `"34.4s"`, `"45.837906927s"`.
pub(crate) fn parse_retry_delay(value: &str) -> Option<Duration> {
    parse_secs_token(value).map(Duration::from_secs)
}

/// Parse a token like `"30"`, `"30s"`, `"5.5s"`, `"2.398s."` into whole
/// seconds.
///
/// Tolerates trailing sentence punctuation so hints embedded in prose (e.g.
/// `"Please try again in 2.398s."`) round-trip cleanly after
/// [`str::split_whitespace`].
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn parse_secs_token(s: &str) -> Option<u64> {
    let s = s.trim_end_matches(['.', ',', ';', ':', ')', '!', '?']);
    let s = s.trim_end_matches('s').trim_end_matches("second");
    s.parse::<f64>()
        .ok()
        .filter(|v| *v > 0.0 && v.is_finite())
        .map(|v| v.ceil() as u64)
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
