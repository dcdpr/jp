//! Test-only support for the Cerebras provider: the request-building seam and
//! the recorded-test route.

use jp_config::model::id::ProviderId;
use serde_json::Value;

use crate::{
    error::Result,
    model::{ModelDetails, ReasoningDetails},
    provider::{
        cerebras::{Cerebras, create_request},
        tests::test_support::{ApiOnlyTestSupport, ApiTestRoute, replay_credential_env},
    },
    query::ChatQuery,
};

impl Cerebras {
    /// Build the Cerebras wire request for `query` and serialize it to JSON
    /// without sending.
    ///
    /// The seam the cross-provider request snapshots go through.
    #[expect(
        clippy::unused_self,
        reason = "uniform per-provider seam; only some providers read instance state"
    )]
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, _) = create_request(model, query)?;
        Ok(request)
    }
}

/// Cerebras's recorded-test route.
pub(crate) static TEST_SUPPORT: ApiOnlyTestSupport = ApiOnlyTestSupport(&API_ROUTE);

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: ProviderId::Cerebras,
    base_url: |config| config.cerebras.base_url.clone(),
    set_base_url: |config, url| config.cerebras.base_url = url,
    use_replay_credentials: |config| {
        config.cerebras.api_key_env = replay_credential_env().into();
    },
    model: || ModelDetails {
        id: "cerebras/gpt-oss-120b".parse().unwrap(),
        display_name: Some("GPT-OSS 120B".to_owned()),
        context_window: Some(131_072),
        max_output_tokens: Some(40_960),
        reasoning: Some(
            ReasoningDetails::leveled(false, true, true, true, false, false).always_on(),
        ),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: Some(true),
        prefill: None,
        subscription: None,
        features: vec![],
    },
};
