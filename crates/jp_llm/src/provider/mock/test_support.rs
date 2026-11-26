//! Test-only support for the mock provider: its recorded-test route.

use jp_config::model::id::ProviderId;

use crate::{
    model::ModelDetails,
    provider::tests::test_support::{ApiOnlyTestSupport, ApiTestRoute},
};

/// The mock provider's recorded-test route.
///
/// It answers in-process, so no traffic reaches the recording server.
pub(crate) static TEST_SUPPORT: ApiOnlyTestSupport = ApiOnlyTestSupport(&API_ROUTE);

static API_ROUTE: ApiTestRoute = ApiTestRoute {
    id: ProviderId::Test,
    base_url: |_| String::new(),
    set_base_url: |_, _| {},
    use_replay_credentials: |_| {},
    model: || ModelDetails::empty("test/mock-model".parse().unwrap()),
};
