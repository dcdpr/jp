use std::{collections::BTreeMap, sync::Arc};

use chrono::{DateTime, Utc};
use datetime_literal::datetime;
use jp_config::{
    AppConfig,
    providers::llm::anthropic::{AnthropicConfig, AuthEntry},
};
use jp_credentials::{
    CATEGORY_LLM, CredentialSecret, CredentialStore, InMemoryCredentialBackend, PROVIDER_ANTHROPIC,
    StoredCredential,
};
use jp_storage::resource_lock::InMemoryResourceLocker;

use crate::provider::anthropic::resolve::{Attempt, Selected};

pub(in crate::provider::anthropic) const NOW: fn() -> DateTime<Utc> =
    || datetime!(2026-07-03 12:00:00 Z);

/// An environment variable that is always set, so `api_key` entries can resolve
/// without mutating the test process environment.
pub(in crate::provider::anthropic) const SET_ENV_VAR: &str =
    if cfg!(windows) { "USERNAME" } else { "USER" };

pub(in crate::provider::anthropic) const MODEL: &str = "claude-opus-4-6";

/// Claude Code login directories for registered subscriptions.
pub(in crate::provider::anthropic) const ACP_SUB_DIR: &str = if cfg!(windows) {
    "C:/accounts/sub"
} else {
    "/accounts/sub"
};
pub(in crate::provider::anthropic) const ACP_SUB2_DIR: &str = if cfg!(windows) {
    "C:/accounts/sub2"
} else {
    "/accounts/sub2"
};

pub(in crate::provider::anthropic) fn anthropic_config(
    auth: &[&str],
    api_key_env: &str,
) -> AnthropicConfig {
    let mut config = AppConfig::new_test().providers.llm.anthropic;
    config.auth = auth.iter().map(|s| s.parse().unwrap()).collect();
    config.api_key_env = api_key_env.to_owned().into();
    config
}

/// A profile that holds a token rather than a Claude Code login.
pub(in crate::provider::anthropic) fn token_profile(token: &str) -> StoredCredential {
    StoredCredential {
        secret: CredentialSecret::Token {
            token: token.to_owned(),
        },
        account_id: Some("uuid-1".to_owned()),
        email: None,
        cooldowns: BTreeMap::new(),
        needs_relogin: false,
        generation: 0,
    }
}

/// A Claude Code login registered with `jp provider llm auth login anthropic`.
pub(in crate::provider::anthropic) fn external_profile(directory: &str) -> StoredCredential {
    StoredCredential {
        secret: CredentialSecret::External {
            directory: directory.into(),
        },
        account_id: None,
        email: None,
        cooldowns: BTreeMap::new(),
        needs_relogin: false,
        generation: 0,
    }
}

pub(in crate::provider::anthropic) fn profile(name: &str) -> AuthEntry {
    AuthEntry::Subscription(Some(name.to_owned()))
}

/// A stored profile as a resolution would report it, at its first generation.
pub(in crate::provider::anthropic) fn selected_profile(name: &str) -> Selected {
    Selected {
        entry: profile(name),
        generation: Some(0),
    }
}

pub(in crate::provider::anthropic) fn entry_of(attempt: &Attempt) -> Option<AuthEntry> {
    attempt.selected.as_ref().map(|s| s.entry.clone())
}

/// A store backed by memory, so a test can observe what resolution persisted
/// without touching the user's real credentials.
pub(in crate::provider::anthropic) fn memory_store(
    profiles: &[(&str, StoredCredential)],
) -> CredentialStore {
    let store = CredentialStore::new(
        Arc::new(InMemoryCredentialBackend::new()),
        Arc::new(InMemoryResourceLocker::new()),
    );

    store
        .mutate(|document| {
            for (name, credential) in profiles {
                document.insert_profile(CATEGORY_LLM, PROVIDER_ANTHROPIC, name, credential.clone());
            }
            Ok(())
        })
        .unwrap();

    store
}

pub(in crate::provider::anthropic) fn stored(
    store: &CredentialStore,
    name: &str,
) -> StoredCredential {
    store
        .load()
        .unwrap()
        .profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC)
        .and_then(|profiles| profiles.get(name))
        .cloned()
        .expect("profile is stored")
}
