//! HTTP client construction for API-key requests.

use std::sync::{Arc, Mutex};

use async_anthropic::{Client, errors::AnthropicError};
use jp_config::providers::llm::anthropic::AnthropicConfig;
use tracing::debug;

use crate::{
    credential::Credential,
    error::{Error, Result},
};

/// Retains a connection pool while the selected credential is unchanged.
#[derive(Debug, Clone, Default)]
pub(super) struct Clients {
    cached: Arc<Mutex<Option<(Credential, Client)>>>,
}

impl Clients {
    /// The client for `credential`, reusing the cached one when it matches.
    ///
    /// Only an API key is accepted: Anthropic subscription requests go through
    /// Claude Code, never over HTTP with a bearer token.
    pub(super) fn get(&self, config: &AnthropicConfig, credential: &Credential) -> Result<Client> {
        let mut cache = self.cached.lock().expect("poisoned");
        if let Some((cached, client)) = cache.as_ref()
            && cached == credential
        {
            return Ok(client.clone());
        }
        let mut builder = Client::builder();
        builder
            .base_url(config.base_url.clone())
            .version("2023-06-01");
        let Credential::ApiKey(key) = credential else {
            return Err(Error::UnsupportedForCredential(
                "Anthropic subscription requests go through Claude Code, not a bearer token"
                    .to_owned(),
            ));
        };
        builder.api_key(key.clone());
        if !config.beta_headers.is_empty() {
            builder.beta(config.beta_headers.join(","));
        }
        debug!(
            betas = %config.beta_headers.join(","),
            "Constructing Anthropic client."
        );
        let client = builder
            .build()
            .map_err(|e| Error::Anthropic(AnthropicError::Unknown(e.to_string())))?;
        *cache = Some((credential.clone(), client.clone()));
        Ok(client)
    }
}
