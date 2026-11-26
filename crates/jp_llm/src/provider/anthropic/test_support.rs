//! Test-only support for the Anthropic provider: a constructor that bypasses
//! the credential chain, the request-building seam, and the recorded-test
//! route.

use jp_config::{model::id::ProviderId, providers::llm::anthropic::AnthropicConfig};
use serde_json::Value;

use super::{Anthropic, BetaFeatures, create_request, http};
use crate::{
    credential::Credential,
    error::Result,
    model::{ModelDetails, ReasoningDetails},
    provider::{
        ApiTestRoute, ProviderTestRoute, ProviderTestSupport, notices::SeenNotices,
        replay_credential_env,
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
        }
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

/// Anthropic's recorded-test route.
///
/// Subscription requests go through Claude Code's ACP adapter, which the
/// HTTP-recording harness cannot reach, so only the metered API is recorded
/// here.
pub(crate) static TEST_SUPPORT: AnthropicTestSupport = AnthropicTestSupport;

pub(crate) struct AnthropicTestSupport;

impl ProviderTestSupport for AnthropicTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        &API_ROUTE
    }
}

static API_ROUTE: ApiTestRoute = ApiTestRoute {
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
};
