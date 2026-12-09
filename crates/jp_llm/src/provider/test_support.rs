//! The recorded-test harness's view of the providers: each provider's routes,
//! the registry that finds them, and the request-building seam the
//! cross-provider request snapshots go through.

use std::{collections::HashMap, path::Path, result};

use jp_config::{model::id::ProviderId, providers::llm::LlmProviderConfig};
use jp_credentials::{CATEGORY_LLM, CredentialStore};
use serde_json::Value;

use crate::{
    credential::Credential,
    error::Result,
    model::ModelDetails,
    provider::{
        DynProvider, anthropic, anthropic::Anthropic, cerebras, cerebras::Cerebras, get_provider,
        google, google::Google, llamacpp, llamacpp::Llamacpp, mock, ollama, ollama::Ollama, openai,
        openai::Openai, openrouter, openrouter::Openrouter, vllm, vllm::Vllm,
    },
    query::ChatQuery,
};

/// Build the provider-native chat request for `query` and serialize it to JSON,
/// without sending it.
///
/// Each arm runs the same builder the live path uses, so a snapshot of the
/// result shows what would go on the wire.
pub(crate) fn build_request_value(
    id: ProviderId,
    config: &LlmProviderConfig,
    model: &ModelDetails,
    query: ChatQuery,
) -> Result<Value> {
    match id {
        ProviderId::Anthropic => {
            // A fixed dummy credential: request construction is independent
            // of the credential's value, and tests must not read the
            // environment or the store.
            Anthropic::with_credential(
                &config.anthropic,
                Credential::ApiKey("test-api-key".to_owned()),
            )
            .request_value(model, query)
        }
        ProviderId::Cerebras => Cerebras::try_from(&config.cerebras)?.request_value(model, query),
        ProviderId::Google => Google::try_from(&config.google)?.request_value(model, query),
        ProviderId::Llamacpp => Llamacpp::try_from(&config.llamacpp)?.request_value(model, query),
        ProviderId::Ollama => Ollama::try_from(&config.ollama)?.request_value(model, query),
        ProviderId::Openai => {
            Openai::with_credential(&config.openai, Credential::ApiKey("test-key".to_owned()))
                .request_value(model, query)
        }
        ProviderId::Openrouter => {
            Openrouter::try_from(&config.openrouter)?.request_value(model, query)
        }
        ProviderId::Vllm => Vllm::try_from(&config.vllm)?.request_value(model, query),
        ProviderId::Test | ProviderId::Deepseek | ProviderId::Xai => {
            unreachable!("{id:?} is not part of the request snapshot suite")
        }
    }
}

/// One endpoint a provider's recorded tests can run against.
///
/// A provider reachable through more than one billing route implements this
/// once per route.
/// The harness drives every route identically, so a route is the only place
/// that knows an endpoint's URL, credentials, construction, or model catalog.
pub(crate) trait ProviderTestRoute: Sync {
    /// The upstream endpoint recordings forward to.
    fn base_url(&self, config: &LlmProviderConfig) -> String;

    /// Point the route at the local recording server.
    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String);

    /// Replace credentials with values that satisfy construction on replay.
    ///
    /// A cassette answers without authenticating, so replay needs a credential
    /// that merely exists.
    /// The default suits a route that needs none.
    fn use_replay_credentials(&self, _config: &mut LlmProviderConfig) {}

    /// Build the provider for this route.
    ///
    /// While recording, the route supplies real credentials from wherever it
    /// natively keeps them, and reports how to refresh them when they are
    /// missing or stale.
    fn provider(
        &self,
        config: &LlmProviderConfig,
        recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String>;

    /// The model this route records against.
    fn model(&self) -> ModelDetails;
}

/// A billing route served through an agent the provider runs, such as Claude
/// Code.
///
/// The agent talks to its upstream over a channel the HTTP recorder cannot see,
/// so the route records and replays that channel itself.
/// It also executes tool calls on its own, through the MCP endpoint in the
/// query's context, instead of handing them back to the caller.
pub(crate) trait AgentTestRoute: Sync {
    /// Build the provider for this route, recording into `cassette` or
    /// replaying it.
    ///
    /// `cassette` names the recording without its extension, which the route
    /// chooses.
    fn provider(
        &self,
        config: &LlmProviderConfig,
        cassette: &Path,
        recording: bool,
    ) -> result::Result<AgentTestProvider, String>;

    /// The model this route records against.
    fn model(&self) -> ModelDetails;
}

/// A provider built by an [`AgentTestRoute`], and what its agent's connections
/// carried.
pub(crate) struct AgentTestProvider {
    pub provider: Box<dyn DynProvider>,
    pub observer: Box<dyn AgentObserver>,
}

/// What an agent route's connections carried, read after each request.
///
/// Neither is visible in the events a query streams: the request JP prepared is
/// handed to the agent outside its protocol, and the agent consumes the tool
/// results it gets back.
pub(crate) trait AgentObserver: Send + Sync {
    /// The requests JP prepared since the last call, one per connection, in the
    /// order the connections opened.
    fn take_prepared(&self) -> Vec<Value>;

    /// Every tool result the agent got back so far, by tool call ID: `Err` for
    /// one reported as an error.
    ///
    /// # Errors
    ///
    /// Returns an error when what the agent received cannot be read.
    fn tool_results(
        &self,
    ) -> result::Result<HashMap<String, result::Result<String, String>>, String>;
}

/// One billing route, as the recorded test harness reaches it.
#[derive(Clone, Copy)]
pub(crate) enum TestRoute {
    /// Reached over HTTP, and recorded by proxying it.
    Http(&'static dyn ProviderTestRoute),

    /// Reached through an agent that runs the tool loop itself.
    Agent(&'static dyn AgentTestRoute),
}

impl TestRoute {
    /// The model this route records against.
    pub(crate) fn model(&self) -> ModelDetails {
        match self {
            Self::Http(route) => route.model(),
            Self::Agent(route) => route.model(),
        }
    }
}

/// A provider's integration with the recorded test harness.
///
/// Implemented once per provider, in that provider's `test_support` module.
/// The defaults describe a provider that bills exactly one way.
pub(crate) trait ProviderTestSupport: Sync {
    /// The provider's metered API route.
    fn api(&self) -> &'static dyn ProviderTestRoute;

    /// The provider's subscription route, when it sells one.
    ///
    /// `None` skips the subscription suite for this provider.
    fn subscription(&self) -> Option<TestRoute> {
        None
    }

    /// Assert that rewriting a request for the subscription route preserves its
    /// meaning.
    ///
    /// Runs for each recorded chat request, before any fixture is involved.
    /// The default suits a provider with a single route, where nothing is
    /// rewritten.
    fn assert_rewrite_preserves_meaning(&self, _model: &ModelDetails, _query: ChatQuery) {}

    /// Reduce a recorded request body to what two recordings of one scenario
    /// must agree on.
    ///
    /// Two jobs, both needing to know the dialect, which is why they are one
    /// method:
    ///
    /// - Strip the dialect, since neither endpoint's shape is the meaning.
    /// - Erase what the model authored: its prose, the arguments it chose, its
    ///   reasoning, and whatever opaque token carries that reasoning back.
    ///
    /// Only the provider can tell those apart, because a key means different
    /// things in different dialects: `input` holds a tool call's arguments for
    /// one provider and the entire conversation for another.
    ///
    /// What survives is what JP decides: the order and roles of the
    /// conversation, the tools it offered, the results it returned, and the
    /// pairing between a call and its result.
    /// [`number_ids`] handles the last of those.
    ///
    /// The default panics rather than returning the body unchanged: two
    /// dialects comparing equal unprojected would be a coincidence.
    fn project_request(&self, _body: &Value) -> Value {
        panic!(
            "this provider records a second route but has no request projection; implement \
             `ProviderTestSupport::project_request` so its two recordings can be compared"
        )
    }
}

/// Replace the given fields' values with the order they first appear in.
///
/// Two recordings never share an id the host minted, so comparing them raw
/// fails on any scenario that replays one.
/// Numbering keeps a call and its result paired, which dropping the ids would
/// not.
///
/// Offered to [`ProviderTestSupport::project_request`]; the caller says which
/// of its fields hold an id.
pub(crate) fn number_ids(value: &mut Value, keys: &[&str]) {
    fn walk(value: &mut Value, keys: &[&str], seen: &mut Vec<String>) {
        match value {
            Value::Array(values) => {
                for value in values {
                    walk(value, keys, seen);
                }
            }
            Value::Object(object) => {
                for (key, value) in object.iter_mut() {
                    if keys.contains(&key.as_str())
                        && let Some(id) = value.as_str()
                    {
                        let position =
                            seen.iter().position(|seen| seen == id).unwrap_or_else(|| {
                                seen.push(id.to_owned());
                                seen.len() - 1
                            });

                        *value = Value::from(format!("#{position}"));
                        continue;
                    }

                    walk(value, keys, seen);
                }
            }
            _ => {}
        }
    }

    walk(value, keys, &mut vec![]);
}

/// The stored profile a subscription recording authenticates with.
///
/// The lowest-named of however many are stored, so two runs land on the same
/// account without one being named.
pub(crate) fn first_stored_profile(provider: &str) -> Option<String> {
    let store = CredentialStore::file_default().ok()?;
    let document = store.load().ok()?;
    let profiles = document.profiles(CATEGORY_LLM, provider)?;

    profiles.keys().min().cloned()
}

/// The environment variable a replayed provider reads its credential from.
///
/// A cassette answers without authenticating, so any variable certain to be set
/// will do.
pub(crate) fn replay_credential_env() -> String {
    if cfg!(windows) { "USERNAME" } else { "USER" }.to_owned()
}

/// A provider's metered API route, as the facts that differ between providers.
pub(crate) struct ApiTestRoute {
    /// The provider this route builds.
    pub id: ProviderId,

    /// Read the route's endpoint out of configuration.
    pub base_url: fn(&LlmProviderConfig) -> String,

    /// Point the route's endpoint at a URL.
    ///
    /// A provider whose client appends an API version writes it here, so the
    /// recording server receives the same path the real endpoint would.
    pub set_base_url: fn(&mut LlmProviderConfig, String),

    /// Give the route a credential that satisfies construction on replay.
    pub use_replay_credentials: fn(&mut LlmProviderConfig),

    /// The model this route records against.
    pub model: fn() -> ModelDetails,
}

impl ProviderTestRoute for ApiTestRoute {
    fn base_url(&self, config: &LlmProviderConfig) -> String {
        (self.base_url)(config)
    }

    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String) {
        (self.set_base_url)(config, url);
    }

    fn use_replay_credentials(&self, config: &mut LlmProviderConfig) {
        (self.use_replay_credentials)(config);
    }

    fn provider(
        &self,
        config: &LlmProviderConfig,
        _recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        // Built through the same entry point production uses, so a change to
        // construction cannot pass tests while breaking the binary.
        get_provider(self.id, config).map_err(|error| error.to_string())
    }

    fn model(&self) -> ModelDetails {
        (self.model)()
    }
}

/// A provider billed exactly one way.
pub(crate) struct ApiOnlyTestSupport(pub &'static ApiTestRoute);

impl ProviderTestSupport for ApiOnlyTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        self.0
    }
}

/// A provider whose test support has not been written.
pub(crate) struct UnsupportedTestRoute(pub ProviderId);

impl ProviderTestRoute for UnsupportedTestRoute {
    fn base_url(&self, _config: &LlmProviderConfig) -> String {
        unimplemented!("{} has no recorded test support", self.0)
    }

    fn set_base_url(&self, _config: &mut LlmProviderConfig, _url: String) {
        unimplemented!("{} has no recorded test support", self.0)
    }

    fn provider(
        &self,
        _config: &LlmProviderConfig,
        _recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        unimplemented!("{} has no recorded test support", self.0)
    }

    fn model(&self) -> ModelDetails {
        unimplemented!("{} has no recorded test support", self.0)
    }
}

static XAI_UNSUPPORTED: UnsupportedTestRoute = UnsupportedTestRoute(ProviderId::Xai);

static DEEPSEEK_UNSUPPORTED: UnsupportedTestRoute = UnsupportedTestRoute(ProviderId::Deepseek);

impl ProviderTestSupport for UnsupportedTestRoute {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        match self.0 {
            ProviderId::Xai => &XAI_UNSUPPORTED,
            _ => &DEEPSEEK_UNSUPPORTED,
        }
    }
}

/// Every provider's integration with the recorded test harness.
///
/// The registry is exhaustive so a provider gaining a second billing route only
/// has to override [`ProviderTestSupport::subscription`]; nothing here or in
/// the harness changes.
pub(crate) fn provider_test_support(id: ProviderId) -> &'static dyn ProviderTestSupport {
    match id {
        ProviderId::Anthropic => &anthropic::tests::test_support::TEST_SUPPORT,
        ProviderId::Cerebras => &cerebras::tests::test_support::TEST_SUPPORT,
        ProviderId::Google => &google::tests::test_support::TEST_SUPPORT,
        ProviderId::Llamacpp => &llamacpp::tests::test_support::TEST_SUPPORT,
        ProviderId::Ollama => &ollama::tests::test_support::TEST_SUPPORT,
        ProviderId::Openai => &openai::tests::test_support::TEST_SUPPORT,
        ProviderId::Openrouter => &openrouter::tests::test_support::TEST_SUPPORT,
        ProviderId::Test => &mock::tests::test_support::TEST_SUPPORT,
        ProviderId::Vllm => &vllm::tests::test_support::TEST_SUPPORT,
        ProviderId::Xai => &XAI_UNSUPPORTED,
        ProviderId::Deepseek => &DEEPSEEK_UNSUPPORTED,
    }
}
