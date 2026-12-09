//! Test-only support for the OpenRouter provider: the request-building seam and
//! the recorded-test route.

use jp_config::model::id::ProviderId;
use serde_json::Value;

use crate::{
    error::Result,
    model::ModelDetails,
    provider::{
        openrouter::{Openrouter, create_request},
        tests::test_support::{ApiOnlyTestSupport, ApiTestRoute, replay_credential_env},
    },
    query::ChatQuery,
};

impl Openrouter {
    /// Build the OpenRouter wire request for `query` and serialize it to JSON
    /// without sending.
    ///
    /// The seam the cross-provider request snapshots go through.
    #[expect(
        clippy::unused_self,
        reason = "uniform per-provider seam; only some providers read instance state"
    )]
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, ..) = create_request(model, query)?;
        Ok(serde_json::to_value(request)?)
    }
}

/// OpenRouter's recorded-test route.
pub(crate) static TEST_SUPPORT: ApiOnlyTestSupport = ApiOnlyTestSupport(&API_ROUTE);

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: ProviderId::Openrouter,
    base_url: |config| config.openrouter.base_url.clone(),
    set_base_url: |config, url| config.openrouter.base_url = url,
    use_replay_credentials: |config| {
        config.openrouter.api_key_env = replay_credential_env().into();
    },
    model: || ModelDetails {
        id: "openrouter/openai/gpt-5-mini".parse().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: None,
        reasoning: None,
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec![],
    },
};
