//! Test-only support for the OpenAI provider: constructors that bypass the
//! credential chain, the request-building seam, the recorded-test routes, and
//! the projection both billing routes are compared through.
//!
//! The platform API and subscription endpoints cannot receive byte-identical
//! requests: the subscription endpoint requires system content in
//! `instructions`, rejects explicit cache breakpoints, and rejects several
//! platform parameters.
//! [`project_body`] strips those transport differences and keeps the request
//! facts that both routes promise to preserve.

use std::{
    result,
    sync::{Arc, Mutex},
    time::Duration,
};

use jp_config::providers::llm::{AuthEntry, LlmProviderConfig, openai::OpenaiConfig};
use jp_credentials::{CredentialStore, PROVIDER_OPENAI};
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt as _, net::TcpStream};

use crate::{
    credential::Credential,
    error::Result,
    model::ModelDetails,
    provider::{
        DynProvider,
        notices::SeenNotices,
        openai::{
            ModelResponse, Openai, PROVIDER, RESET_PROPAGATION_BUDGET, RESET_RETRY_INTERVAL,
            create_request, map_model, prepare_subscription_request, resolve,
        },
        tests::test_support::{
            ApiTestRoute, ProviderTestRoute, ProviderTestSupport, TestRoute, first_stored_profile,
            number_ids, replay_credential_env,
        },
    },
    query::ChatQuery,
};

impl Openai {
    /// Build a provider around an explicit credential, bypassing the chain.
    ///
    /// Test seam: no environment or store access, no preflight.
    // qual:allow(dry, boilerplate) reason: "copies fields out of a borrowed config; no `From` conversion applies"
    pub(crate) fn with_credential(config: &OpenaiConfig, credential: Credential) -> Self {
        Self {
            config: config.clone(),
            store: None,
            fixed_credential: Some((credential, resolve::Attribution::default())),
            base_url: config.base_url.clone(),
            codex_base_url: config.codex_base_url.clone(),
            reset_budget: RESET_PROPAGATION_BUDGET,
            reset_interval: RESET_RETRY_INTERVAL,
            pending_redemption: Arc::new(Mutex::new(None)),
            client_cache: Arc::new(Mutex::new(None)),
            seen_notices: SeenNotices::default(),
        }
    }

    /// Build a provider that resolves its chain against `store`.
    ///
    /// Test seam: the chain walks an in-memory store instead of the user's, and
    /// no preflight runs.
    pub(crate) fn with_store(config: &OpenaiConfig, store: CredentialStore) -> Self {
        Self {
            store: Some(store),
            fixed_credential: None,
            ..Self::with_credential(config, Credential::ApiKey(String::new()))
        }
    }

    /// Override the rate-limit reset retry budget and polling interval.
    pub(crate) fn with_reset_timing(mut self, budget: Duration, interval: Duration) -> Self {
        self.reset_budget = budget;
        self.reset_interval = interval;
        self
    }

    /// Build a provider around an explicit subscription credential.
    ///
    /// Test seam for recording and replaying the subscription endpoint without
    /// reading the user's credential store.
    pub(crate) fn with_subscription_credential(
        config: &OpenaiConfig,
        token: String,
        account_id: String,
    ) -> Self {
        let mut provider = Self::with_credential(config, Credential::Bearer(token));
        let Some((_, attribution)) = &mut provider.fixed_credential else {
            unreachable!("with_credential always sets a fixed credential");
        };
        attribution.account_id = Some(account_id);
        provider
    }

    /// Build the OpenAI wire request for `query` and serialize it to JSON
    /// without sending.
    /// Test-only seam for snapshotting request construction (notably compaction
    /// projection) across providers.
    #[expect(
        clippy::unused_self,
        reason = "uniform per-provider seam; only some providers read instance state"
    )]
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, ..) = create_request(model, query)?;
        Ok(serde_json::to_value(request)?)
    }
}

pub(crate) fn catalog_model_details(name: &str) -> ModelDetails {
    map_model(ModelResponse::named(name.to_owned())).expect("a valid OpenAI model id")
}

/// `OpenAI`'s recorded-test routes (API key and `ChatGPT` subscription).
pub(crate) static TEST_SUPPORT: OpenaiTestSupport = OpenaiTestSupport;

pub(crate) struct OpenaiTestSupport;

impl ProviderTestSupport for OpenaiTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        &API_ROUTE
    }

    fn subscription(&self) -> Option<TestRoute> {
        Some(TestRoute::Http(&SUBSCRIPTION_ROUTE))
    }

    fn assert_rewrite_preserves_meaning(&self, model: &ModelDetails, query: ChatQuery) {
        assert_rewrite_preserves_meaning(model, query);
    }

    fn project_request(&self, body: &Value) -> Value {
        project_body(body)
    }
}

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: PROVIDER,
    base_url: |config| config.openai.base_url.clone(),
    set_base_url: |config, url| config.openai.base_url = url,
    use_replay_credentials: |config| {
        config.openai.api_key_env = replay_credential_env().into();
    },
    // Use `SHARED_TEST_MODEL` from the catalog so the API and subscription
    // routes record with identical model settings (reasoning, caching, and
    // sampling).
    model: || catalog_model_details(SHARED_TEST_MODEL),
};

/// The model both recorded routes use.
///
/// Served by a subscription and by the API, and the cheapest model that carries
/// the full GPT-5.6 feature set.
pub(crate) const SHARED_TEST_MODEL: &str = "gpt-5.6-luna";

static SUBSCRIPTION_ROUTE: SubscriptionTestRoute = SubscriptionTestRoute;

/// The `ChatGPT` subscription route.
///
/// Recording authenticates exactly as a user's own machine does: through the
/// credential store, resolved by the same chain a real request walks.
/// Logging in is a one-time `jp provider llm auth login openai`, and refresh
/// and rotation are then the production code's problem rather than the
/// harness's.
pub(crate) struct SubscriptionTestRoute;

impl ProviderTestRoute for SubscriptionTestRoute {
    fn base_url(&self, config: &LlmProviderConfig) -> String {
        config.openai.codex_base_url.clone()
    }

    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String) {
        // The recording proxy forwards only the request path to the upstream
        // host and drops any path prefix on the target URL. Include
        // `/backend-api/codex` in `codex_base_url` so requests reach
        // `/backend-api/codex/responses`.
        config.openai.codex_base_url = format!("{url}/backend-api/codex");
    }

    fn provider(
        &self,
        config: &LlmProviderConfig,
        recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        // A replayed cassette answers without authenticating, so the token only
        // has to exist. Reading the store on replay would make the suite
        // depend on the machine running it.
        if !recording {
            return Ok(Box::new(Openai::with_subscription_credential(
                &config.openai,
                "test-token".to_owned(),
                "test-account".to_owned(),
            )));
        }

        let profile = first_stored_profile(PROVIDER_OPENAI).ok_or(
            "recording needs a stored ChatGPT subscription; run `jp provider llm auth login \
             openai` once",
        )?;

        let mut config = config.openai.clone();
        config.auth = vec![AuthEntry::Subscription(Some(profile))];

        Openai::new(&config)
            .map(|provider| Box::new(provider) as Box<dyn DynProvider>)
            .map_err(|error| error.to_string())
    }

    fn model(&self) -> ModelDetails {
        catalog_model_details(SHARED_TEST_MODEL)
    }
}

/// Read one HTTP request's target and body from `socket`.
pub(crate) async fn read_request(socket: &mut TcpStream) -> (String, String) {
    let (head, body) = read_raw_request(socket).await;
    let target = head
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();

    (target, body)
}

/// Read one HTTP request's head (request line and headers) and body from
/// `socket`.
pub(crate) async fn read_raw_request(socket: &mut TcpStream) -> (String, String) {
    let mut raw = vec![];
    let mut chunk = [0u8; 1024];

    loop {
        let read = socket.read(&mut chunk).await.unwrap();
        raw.extend_from_slice(&chunk[..read]);

        let text = String::from_utf8_lossy(&raw).to_string();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };

        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);

        if body.len() >= length || read == 0 {
            return (head.to_owned(), body.to_owned());
        }
    }
}

/// Assert that rewriting a request for the subscription host preserves its
/// meaning.
///
/// A property of [`prepare_subscription_request`] alone: one request is built,
/// a copy is rewritten, and the two projections are compared.
/// The test harness compares two recordings with the same projection, through
/// [`project_body`].
pub(crate) fn assert_rewrite_preserves_meaning(model: &ModelDetails, query: ChatQuery) {
    let (api, ..) = create_request(model, query).expect("a valid OpenAI test request");
    let mut subscription = api.clone();
    prepare_subscription_request(&mut subscription);

    let api = project(&api);
    let subscription = project(&subscription);

    assert_eq!(
        api, subscription,
        "OpenAI API and subscription requests differ semantically"
    );
}

/// The request facts both billing routes promise to preserve.
///
/// Fields absent from this projection are measured endpoint differences, not
/// ignored semantics:
///
/// - `max_output_tokens`, sampling controls, truncation, metadata, user and
///   previous-response state are unsupported by the subscription endpoint.
/// - content breakpoints are unsupported there, and explicit cache mode is
///   dropped with them; `prompt_cache_key` is preserved and compared.
///   `prompt_cache_options.ttl` is preserved but not compared.
/// - `stream` is a transport choice made by the client method.
fn project(request: &openai_responses::types::Request) -> Value {
    let request = serde_json::to_value(request).expect("a serializable OpenAI request");
    project_body(&request)
}

/// The same projection, over a request body read back from a recording.
pub(crate) fn project_body(request: &Value) -> Value {
    let request = request.clone();
    let system = system_prompt(&request);
    let input = conversation_input(&request);

    let mut projected = json!({
        "model": request.get("model"),
        "system": system,
        "input": input,
        "include": request.get("include"),
        "parallel_tool_calls": request.get("parallel_tool_calls"),
        "prompt_cache_key": request.get("prompt_cache_key"),
        "reasoning": request.get("reasoning"),
        "service_tier": request.get("service_tier"),
        "store": request.get("store"),
        "text": request.get("text"),
        "tool_choice": request.get("tool_choice"),
        "tools": request.get("tools"),
    });

    // Both are minted by the host: `id` on a replayed message or reasoning
    // item, `call_id` pairing a function call with its output.
    number_ids(&mut projected, &["id", "call_id"]);

    projected
}

/// Erase what the model contributed to one input item.
///
/// A key is only model-authored where the item type says so: `text` belongs to
/// the model inside an assistant message and to JP inside a system one, and
/// `arguments` is a tool call's while `input` at the top of the body is the
/// whole conversation.
fn erase_model_output(item: &mut Value) {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
    let role = item.get("role").and_then(Value::as_str).unwrap_or_default();

    match kind {
        "message" if role == "assistant" => {
            if let Some(content) = item.get_mut("content") {
                replace_text(content);
            }
        }

        // The summary is the model's account of its own reasoning; the
        // encrypted blob is that reasoning in a form only the host reads.
        "reasoning" => {
            if let Some(summary) = item.get_mut("summary") {
                replace_text(summary);
            }
            if let Some(encrypted) = item.get_mut("encrypted_content")
                && encrypted.is_string()
            {
                *encrypted = Value::from("<opaque>");
            }
        }

        "function_call" => {
            if let Some(arguments) = item.get_mut("arguments") {
                *arguments = Value::from("<model arguments>");
            }
        }

        _ => {}
    }
}

/// Stand a placeholder in for every `text` under one content value.
fn replace_text(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(replace_text),
        Value::Object(object) => {
            for (key, value) in object.iter_mut() {
                if key == "text" && value.is_string() {
                    *value = Value::from("<model prose>");
                } else {
                    replace_text(value);
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Read system content from either dialect.
fn system_prompt(request: &Value) -> String {
    if let Some(instructions) = request.get("instructions").and_then(Value::as_str) {
        return instructions.to_owned();
    }

    request
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("system"))
        .flat_map(message_text)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Read every text block from one input message.
fn message_text(message: &Value) -> Vec<String> {
    let Some(content) = message.get("content") else {
        return vec![];
    };

    if let Some(text) = content.as_str() {
        return vec![text.to_owned()];
    }

    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// Conversation input, with system messages, cache-marker syntax, and
/// everything the model authored removed.
fn conversation_input(request: &Value) -> Value {
    let mut input = request
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("role").and_then(Value::as_str) != Some("system"))
        .cloned()
        .collect::<Vec<_>>();

    for item in &mut input {
        remove_cache_markers(item);
        erase_model_output(item);
    }

    Value::Array(input)
}

/// Remove explicit cache-marker syntax wherever a content block carries it.
fn remove_cache_markers(value: &mut Value) {
    match value {
        Value::Array(values) => {
            for value in values {
                remove_cache_markers(value);
            }
        }
        Value::Object(object) => {
            object.remove("prompt_cache_breakpoint");
            for value in object.values_mut() {
                remove_cache_markers(value);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
