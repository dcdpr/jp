//! Anthropic credential mechanics.
//!
//! `AnthropicAuth` delegates subscription login, status, and logout to Claude
//! Code.
//! JP does not store Anthropic subscription tokens, so the token-based
//! [`ProviderAuth`] methods return an error directing users to Claude Code.

use std::{error::Error as StdError, future};

use camino::Utf8Path;

use super::acp;
use crate::credential::{AccountIdentity, DynExternalAuth, ExternalAuth, ProviderAuth};

/// Error and hint message for token-based [`ProviderAuth`] methods.
const SIGN_IN_HINT: &str = "Anthropic subscriptions authenticate through Claude Code rather than \
                            a stored token; run `jp provider llm auth login anthropic --name \
                            <name>`.";

/// Anthropic's [`ProviderAuth`] implementation.
#[derive(Debug, Clone, Copy)]
pub struct AnthropicAuth;

impl ProviderAuth for AnthropicAuth {
    fn external_auth(&self) -> Option<&dyn DynExternalAuth> {
        Some(self)
    }

    fn setup_token_hint(&self) -> &'static str {
        SIGN_IN_HINT
    }

    fn recover_identity(
        &self,
        _token: &str,
    ) -> impl Future<Output = Result<AccountIdentity, Box<dyn StdError + Send + Sync>>> + Send {
        future::ready(Err(SIGN_IN_HINT.into()))
    }
}

impl ExternalAuth for AnthropicAuth {
    fn directory_name(&self) -> &'static str {
        "claude"
    }

    async fn login(
        &self,
        directory: &Utf8Path,
    ) -> Result<AccountIdentity, Box<dyn StdError + Send + Sync>> {
        Ok(acp::login(directory).await?)
    }

    async fn status(
        &self,
        directory: &Utf8Path,
    ) -> Result<Option<AccountIdentity>, Box<dyn StdError + Send + Sync>> {
        Ok(acp::login_status(directory).await?)
    }

    async fn logout(&self, directory: &Utf8Path) -> Result<(), Box<dyn StdError + Send + Sync>> {
        Ok(acp::logout(directory).await?)
    }
}
