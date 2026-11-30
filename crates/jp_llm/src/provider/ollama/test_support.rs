//! Test-only support for the Ollama provider: the request-building seam and the
//! recorded-test route.

use jp_config::model::id::ProviderId;
use serde_json::Value;

use crate::{
    error::Result,
    model::ModelDetails,
    provider::{
        ollama::{Ollama, create_request},
        tests::test_support::{ApiOnlyTestSupport, ApiTestRoute},
    },
    query::ChatQuery,
};

impl Ollama {
    /// Build the Ollama wire request for `query` and serialize it to JSON
    /// without sending.
    ///
    /// The seam the cross-provider request snapshots go through.
    #[expect(
        clippy::unused_self,
        reason = "uniform per-provider seam; only some providers read instance state"
    )]
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, _) = create_request(model, query)?;
        Ok(serde_json::to_value(request)?)
    }
}

/// Ollama's recorded-test route.
///
/// A local server needs no credential, so replay leaves configuration alone.
pub(crate) static TEST_SUPPORT: ApiOnlyTestSupport = ApiOnlyTestSupport(&API_ROUTE);

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: ProviderId::Ollama,
    base_url: |config| config.ollama.base_url.clone(),
    set_base_url: |config, url| config.ollama.base_url = url,
    use_replay_credentials: |_| {},
    model: || ModelDetails::empty("ollama/qwen3.5:9b".parse().unwrap()),
};
