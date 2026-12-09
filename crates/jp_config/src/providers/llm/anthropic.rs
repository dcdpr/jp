//! Anthropic provider configuration.

use std::collections::BTreeMap;

use schematic::{Config, ConfigEnum, ConfigError};
use serde::{Deserialize, Serialize};

// Re-exported so `providers.llm.anthropic`'s own chain type is reachable
// alongside its config, though the grammar itself is shared.
pub use crate::providers::llm::{AuthEntry, AuthEntryParseError};
use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_mergeable_vec},
    fill::FillDefaults,
    internal::merge::vec_with_strategy,
    partial::{ToPartial, partial_opt},
    types::{api_key_env::ApiKeyEnv, vec::MergeableVec},
    validate::Validator,
};

/// The configuration path the credential chain lives at.
const AUTH_KEY: &str = "providers.llm.anthropic.auth";

/// Anthropic provider configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct AnthropicConfig {
    /// The credentials a request may authenticate with, in fallback order.
    ///
    /// Defaults to `["api_key"]`.
    ///
    /// Each entry selects a credential source:
    ///
    /// - `api_key`: Metered billing, using the key `api_key_env` names.
    /// - `api_key:<name>`: Metered billing with the named key, when
    ///   `api_key_env` maps several.
    /// - `subscription`: A plan's allowance, using Claude Code's active login
    ///   with `subscription_flow = "acp"`, or the sole JP-stored credential
    ///   with `subscription_flow = "direct"`.
    /// - `subscription:<name>`: A registered Claude Code login with
    ///   `subscription_flow = "acp"`, or a named JP-stored credential with
    ///   `subscription_flow = "direct"`.
    ///   Manual ACP directories may also be configured in `acp_config_dirs`.
    ///
    /// `api` and `sub` are accepted as shorthand for the two kinds.
    /// Names are case-sensitive.
    ///
    /// Entries are tried in order: when one cannot produce a usable credential,
    /// JP continues with the next.
    /// Listing `api_key` after a subscription profile authorizes continuing on
    /// per-token billing once the subscription allowance is gone.
    ///
    /// Replaces the chain from earlier config layers rather than extending it.
    ///
    /// ```toml
    /// [providers.llm.anthropic]
    /// auth = ["subscription", "api_key"]
    /// ```
    #[setting(default = vec![AuthEntry::ApiKey(None)])]
    pub auth: Vec<AuthEntry>,

    /// How subscription requests reach Anthropic.
    ///
    /// Defaults to `acp`: use `claude-agent-acp` and Claude Code's active
    /// subscription login.
    /// Install `@agentclientprotocol/claude-agent-acp@0.102.0` and sign in with
    /// `jp provider llm auth login anthropic --name personal`.
    /// Named subscriptions select their registered login directory.
    ///
    /// Set to `direct` to use JP-stored subscription credentials through direct
    /// HTTP requests.
    /// This is an explicit opt-in to that flow's account-policy risk.
    /// JP never falls back from `acp` to `direct` automatically.
    /// API-key entries are unaffected and require no external runtime.
    #[setting(default)]
    pub subscription_flow: SubscriptionFlow,

    /// Manual Claude Code login directories for named subscriptions.
    ///
    /// Defaults to an empty map.
    /// Logins registered by `jp provider llm auth login` do not need an entry
    /// here.
    /// A manual entry sharing a registered name must point to the same
    /// directory.
    /// Each value must be an absolute path, with no `~` or environment-variable
    /// expansion.
    /// Sign in using the same path as `CLAUDE_CONFIG_DIR` with
    /// `claude-agent-acp --cli auth login --claudeai`.
    /// Claude Code stores and refreshes the credentials; JP does not read them.
    ///
    /// With `subscription_flow = "acp"`, `sub:personal` selects the `personal`
    /// entry.
    /// An unnamed `subscription` retains the inherited Claude Code login.
    /// This map is ignored by the `direct` flow.
    /// Automatic quota fallback requires registered logins.
    /// JP does not record cooldowns for directory-only mappings.
    ///
    /// Replaces the map from earlier configuration layers.
    ///
    /// ```toml
    /// [providers.llm.anthropic.acp_config_dirs]
    /// personal = "/absolute/path/to/claude/personal"
    /// ```
    #[setting(default)]
    pub acp_config_dirs: BTreeMap<String, String>,

    /// Environment variable that contains the API key.
    ///
    /// A map names several keys, each selectable from the `auth` chain as
    /// `api_key:<name>`.
    /// Each key is a variable, or a list read the same way as below:
    ///
    /// ```toml
    /// api_key_env = { work = "WORK_ANTHROPIC_KEY", personal = "MY_ANTHROPIC_KEY" }
    /// ```
    ///
    /// A list is one key, read from the first variable that holds a non-empty
    /// value:
    ///
    /// ```toml
    /// api_key_env = ["WORK_ANTHROPIC_KEY", "MY_ANTHROPIC_KEY"]
    /// ```
    #[setting(default = "ANTHROPIC_API_KEY")]
    pub api_key_env: ApiKeyEnv,

    /// The base URL to use for API requests.
    #[setting(default = "https://api.anthropic.com")]
    pub base_url: String,

    /// Whether to chain multiple requests when a request is stopped early due
    /// to exceeding the maximum number of tokens allowed by the model.
    ///
    /// This is enabled by default, but even when enabled, if you explicitly set
    /// the model's `max_tokens` parameter, the request will not be chained when
    /// that limit is reached.
    /// This allows for better cost control.
    #[setting(default = true)]
    pub chain_on_max_tokens: bool,

    /// Additional Anthropic beta features to enable via the `anthropic-beta`
    /// header.
    ///
    /// Defaults to an empty list.
    /// JP automatically adds beta headers required by its own requests (such as
    /// fast mode), so you do not need to list them here.
    ///
    /// ```toml
    /// [providers.llm.anthropic]
    /// beta_headers = ["interleaved-thinking-2025-05-14"]
    /// ```
    ///
    /// See <https://platform.claude.com/docs/en/api/beta-headers> for available
    /// beta headers.
    #[setting(
        default = MergeableVec::default(),
        partial_via = MergeableVec::<String>,
        merge = vec_with_strategy,
    )]
    pub beta_headers: Vec<String>,
}

impl Validator for AnthropicConfig {
    /// Rejects an `auth` chain that is empty or repeats an entry.
    ///
    /// An unrecognized entry is rejected earlier, when the string is parsed
    /// into an [`AuthEntry`].
    fn validate(&self) -> Result<(), ConfigError> {
        AuthEntry::validate_chain(&self.auth, AUTH_KEY)
    }
}

impl AssignKeyValue for PartialAnthropicConfig {
    fn assign(&mut self, mut kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "api_key_env" => self.api_key_env = kv.try_some_value()?,
            "base_url" => self.base_url = kv.try_some_string()?,
            "subscription_flow" => self.subscription_flow = kv.try_some_object_or_from_str()?,
            "acp_config_dirs" => {
                self.acp_config_dirs = if kv.is_json_null() {
                    None
                } else {
                    Some(kv.try_object()?)
                };
            }
            _ if kv.p("acp_config_dirs") => {
                let name = kv.key_string();
                let directory = kv.try_some_string()?;
                let directories = self.acp_config_dirs.get_or_insert_default();
                if let Some(directory) = directory {
                    directories.insert(name, directory);
                } else {
                    directories.remove(&name);
                }
            }
            "chain_on_max_tokens" => self.chain_on_max_tokens = kv.try_some_bool()?,
            _ if kv.p("auth") => {
                kv.try_some_vec(&mut self.auth, |kv| match kv.value.into_value() {
                    serde_json::Value::String(s) => s.parse().map_err(Into::into),
                    value => Err(format!("expected a string, got {value}").into()),
                })?;
            }
            _ if kv.p("beta_headers") => {
                kv.try_some_mergeable_strings(&mut self.beta_headers, vec_with_strategy)?;
            }
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialAnthropicConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            auth: delta_opt(self.auth.as_ref(), next.auth),
            subscription_flow: delta_opt(self.subscription_flow.as_ref(), next.subscription_flow),
            acp_config_dirs: delta_opt(self.acp_config_dirs.as_ref(), next.acp_config_dirs),
            api_key_env: delta_opt(self.api_key_env.as_ref(), next.api_key_env),
            base_url: delta_opt(self.base_url.as_ref(), next.base_url),
            chain_on_max_tokens: delta_opt(
                self.chain_on_max_tokens.as_ref(),
                next.chain_on_max_tokens,
            ),
            beta_headers: delta_opt_mergeable_vec(self.beta_headers.as_ref(), next.beta_headers),
        }
    }

    // No `delta_with_unsets`: `auth` and `acp_config_dirs` merge by replacement
    // and `beta_headers` carries its own strategy, so every field here is
    // reachable by merging and none needs a path reported. The default
    // implementation, which is the plain diff, is correct.
}

impl FillDefaults for PartialAnthropicConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            auth: self.auth.or(defaults.auth),
            subscription_flow: self.subscription_flow.or(defaults.subscription_flow),
            acp_config_dirs: self.acp_config_dirs.or(defaults.acp_config_dirs),
            api_key_env: self.api_key_env.or(defaults.api_key_env),
            base_url: self.base_url.or(defaults.base_url),
            chain_on_max_tokens: self.chain_on_max_tokens.or(defaults.chain_on_max_tokens),
            beta_headers: self.beta_headers.or(defaults.beta_headers),
        }
    }
}

impl ToPartial for AnthropicConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            auth: partial_opt(&self.auth, defaults.auth),
            subscription_flow: partial_opt(&self.subscription_flow, defaults.subscription_flow),
            acp_config_dirs: partial_opt(&self.acp_config_dirs, defaults.acp_config_dirs),
            api_key_env: partial_opt(&self.api_key_env, defaults.api_key_env),
            base_url: partial_opt(&self.base_url, defaults.base_url),
            chain_on_max_tokens: partial_opt(
                &self.chain_on_max_tokens,
                defaults.chain_on_max_tokens,
            ),
            beta_headers: partial_opt(
                &MergeableVec::from(self.beta_headers.clone()),
                defaults.beta_headers,
            ),
        }
    }
}

/// The implementation used for subscription authentication entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionFlow {
    /// Claude Code's active subscription login through the ACP adapter.
    #[default]
    Acp,
    /// Direct HTTP requests authenticated with JP-stored subscription tokens.
    Direct,
}

#[cfg(test)]
#[path = "anthropic_tests.rs"]
mod tests;
