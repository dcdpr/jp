//! Test-only support for the vLLM provider: the request-building seam and the
//! recorded-test route.

use jp_config::model::id::ProviderId;
use serde_json::Value;

use crate::{
    error::Result,
    model::ModelDetails,
    provider::{
        tests::test_support::{ApiOnlyTestSupport, ApiTestRoute, replay_credential_env},
        vllm::{Vllm, create_request},
    },
    query::ChatQuery,
};

impl Vllm {
    /// Build the vLLM wire request for `query` and serialize it to JSON without
    /// sending.
    ///
    /// The seam the cross-provider request snapshots go through.
    #[expect(
        clippy::unused_self,
        reason = "uniform per-provider seam; only some providers read instance state"
    )]
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, ..) = create_request(model, query)?;
        Ok(request)
    }
}

/// vLLM's recorded-test route.
pub(crate) static TEST_SUPPORT: ApiOnlyTestSupport = ApiOnlyTestSupport(&API_ROUTE);

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: ProviderId::Vllm,
    base_url: |config| config.vllm.base_url.clone(),
    set_base_url: |config, url| config.vllm.base_url = url,
    use_replay_credentials: |config| {
        config.vllm.api_key_env = replay_credential_env().into();
    },
    // Matches the recording deployment's model and its `max_model_len` context
    // window.
    model: || ModelDetails {
        id: "vllm/Qwen/Qwen3.8-27B-FP8".parse().unwrap(),
        display_name: None,
        context_window: Some(1_000_000),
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
