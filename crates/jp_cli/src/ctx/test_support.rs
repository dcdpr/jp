//! Test doubles for the context's dependencies.

use std::sync::Arc;

use jp_config::{model::id::ProviderId, providers::llm::LlmProviderConfig};
use jp_llm::DynProvider;

use crate::{Result, ctx::ProviderFactory};

/// Hands out one provider, whatever model a turn asks for.
pub(crate) struct FixedProvider(pub(crate) Arc<dyn DynProvider>);

impl ProviderFactory for FixedProvider {
    fn provider(
        &self,
        _id: ProviderId,
        _config: &LlmProviderConfig,
    ) -> Result<Arc<dyn DynProvider>> {
        Ok(self.0.clone())
    }
}
