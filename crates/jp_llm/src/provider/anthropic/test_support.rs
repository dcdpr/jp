//! Test-only support for the Anthropic provider: a constructor that bypasses
//! the credential chain, the request-building seam, and the recorded-test
//! routes.

use std::{path::Path, result};

use async_anthropic::types::PrefixMismatchBehavior;
use jp_config::{
    model::id::ProviderId,
    providers::llm::{
        LlmProviderConfig,
        anthropic::{AnthropicConfig, AuthEntry},
    },
};
use serde_json::Value;

use crate::{
    credential::Credential,
    error::Result,
    model::{ModelDetails, ReasoningDetails},
    provider::{
        DynProvider,
        anthropic::{
            Anthropic, BetaFeatures, acp,
            acp::tests::test_support::{Observed, recording_login},
            create_request, http,
        },
        notices::SeenNotices,
        tests::test_support::{
            AgentTestProvider, AgentTestRoute, ApiTestRoute, ProviderTestRoute,
            ProviderTestSupport, TestRoute, replay_credential_env,
        },
    },
    query::ChatQuery,
};

impl Anthropic {
    /// Build a provider around an explicit credential, bypassing the chain.
    ///
    /// Test seam: no environment or store access, no preflight.
    pub(crate) fn with_credential(config: &AnthropicConfig, credential: Credential) -> Self {
        Anthropic {
            config: config.clone(),
            beta: BetaFeatures(config.beta_headers.clone()),
            chain_on_max_tokens: config.chain_on_max_tokens,
            store: None,
            fixed_credential: Some(credential),
            client_cache: http::Clients::default(),
            seen_notices: SeenNotices::default(),
            acp: acp::Runtime::default(),
            check_login: acp::inspect_login,
            prefix_mismatch: PrefixMismatchBehavior::DropBlock,
        }
    }

    /// Override the `prefix_mismatch_behavior` sent in `block_binding`.
    pub(crate) fn with_prefix_mismatch(mut self, behavior: PrefixMismatchBehavior) -> Self {
        self.prefix_mismatch = behavior;
        self
    }

    /// Build the Anthropic wire request for `query` and serialize it to JSON
    /// without sending.
    /// Test-only seam for snapshotting request construction (notably compaction
    /// projection) across providers.
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, ..) = create_request(model, query, true, &self.beta)?;
        Ok(serde_json::to_value(request)?)
    }
}

/// Anthropic's recorded-test routes: the metered API over HTTP, and the
/// subscription through Claude Code.
pub(crate) static TEST_SUPPORT: AnthropicTestSupport = AnthropicTestSupport;

pub(crate) struct AnthropicTestSupport;

impl ProviderTestSupport for AnthropicTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        &API_ROUTE
    }

    fn subscription(&self) -> Option<TestRoute> {
        Some(TestRoute::Agent(&SUBSCRIPTION_ROUTE))
    }
}

/// The name a recording selects its Claude Code login by.
const RECORDING_LOGIN: &str = "recording";

static SUBSCRIPTION_ROUTE: SubscriptionTestRoute = SubscriptionTestRoute;

/// The subscription route, through Claude Code's ACP adapter.
///
/// Requests take the production path, `start_query`, with only the provider's
/// ACP runtime swapped: recording reaches the installed adapter and writes its
/// JSON-RPC traffic into the cassette, and replay answers from that traffic
/// without spawning anything.
/// Replay also skips the login check, which would otherwise run the installed
/// adapter.
struct SubscriptionTestRoute;

impl AgentTestRoute for SubscriptionTestRoute {
    fn provider(
        &self,
        config: &LlmProviderConfig,
        cassette: &Path,
        recording: bool,
    ) -> result::Result<AgentTestProvider, String> {
        let observed = Observed::new(cassette.with_extension("jsonl"));
        let mut config = config.anthropic.clone();

        let runtime = if recording {
            // A registered login is selected by name, the way `--auth
            // sub:<name>` selects one; without one, Claude Code's inherited
            // login is used.
            config.auth = match recording_login() {
                Some(directory) => {
                    config
                        .acp_config_dirs
                        .insert(RECORDING_LOGIN.to_owned(), directory.into_string());
                    vec![AuthEntry::Subscription(Some(RECORDING_LOGIN.to_owned()))]
                }
                None => vec![AuthEntry::Subscription(None)],
            };
            acp::Runtime::recording(&observed)
        } else {
            config.auth = vec![AuthEntry::Subscription(None)];
            acp::Runtime::replaying(&observed)?
        };

        let mut provider = Anthropic::new(&config)
            .map_err(|error| error.to_string())?
            .with_prefix_mismatch(PrefixMismatchBehavior::Error);
        provider.acp = runtime;
        if !recording {
            provider.check_login = |_| Box::pin(async { Ok(()) });
        }
        Ok(AgentTestProvider {
            provider: Box::new(provider),
            observer: Box::new(observed),
        })
    }

    fn model(&self) -> ModelDetails {
        acp::model_details(&"claude-haiku-5-5".parse().unwrap())
    }
}

static API_ROUTE: StrictApiTestRoute = StrictApiTestRoute(ApiTestRoute {
    id: ProviderId::Anthropic,
    base_url: |config| config.anthropic.base_url.clone(),
    set_base_url: |config, url| config.anthropic.base_url = url,
    use_replay_credentials: |config| {
        config.anthropic.api_key_env = replay_credential_env().into();
    },
    model: || ModelDetails {
        id: "anthropic/claude-haiku-4-5".parse().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["interleaved-thinking", "context-editing"],
    },
});

/// The metered API test route.
///
/// Configures the provider with `prefix_mismatch_behavior = "error"` so that a
/// recorded test modifying `system`, `tools`, or an earlier message fails with
/// HTTP 400 instead of silently dropping thinking blocks.
pub(crate) struct StrictApiTestRoute(ApiTestRoute);

impl ProviderTestRoute for StrictApiTestRoute {
    fn base_url(&self, config: &LlmProviderConfig) -> String {
        self.0.base_url(config)
    }

    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String) {
        self.0.set_base_url(config, url);
    }

    fn use_replay_credentials(&self, config: &mut LlmProviderConfig) {
        self.0.use_replay_credentials(config);
    }

    fn provider(
        &self,
        config: &LlmProviderConfig,
        _recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        // `Anthropic::new` is what `get_provider` calls for this provider.
        Anthropic::new(&config.anthropic)
            .map(|provider| {
                Box::new(provider.with_prefix_mismatch(PrefixMismatchBehavior::Error))
                    as Box<dyn DynProvider>
            })
            .map_err(|error| error.to_string())
    }

    fn model(&self) -> ModelDetails {
        self.0.model()
    }
}
