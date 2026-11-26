//! Anthropic credential mechanics.
//!
//! `AnthropicAuth` delegates subscription login, status, and logout to Claude
//! Code.
//! JP stores no Anthropic subscription tokens of its own, so the token-based
//! [`ProviderAuth`] methods only report that.

use std::{error::Error as StdError, future};

use camino::Utf8Path;

use super::acp;
use crate::credential::{AccountIdentity, DynExternalAuth, ExternalAuth, ProviderAuth};

/// How Anthropic subscriptions sign in, for every message that would otherwise
/// ask for a token.
const SIGN_IN_HINT: &str = "Anthropic subscriptions sign in through Claude Code, and JP stores no \
                            Anthropic token; run `jp provider llm auth login anthropic --name \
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
