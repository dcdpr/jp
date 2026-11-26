use std::{collections::BTreeMap, sync::Arc};

use assert_matches::assert_matches;
use datetime_literal::datetime;
use jp_config::types::api_key_env::ApiKeyEnv;
use jp_credentials::InMemoryCredentialBackend;
use jp_storage::resource_lock::InMemoryResourceLocker;
use test_log::test;

use super::*;
use crate::StreamErrorKind;

const NOW: fn() -> DateTime<Utc> = || datetime!(2026-07-03 12:00:00 Z);

/// An environment variable that is always set, so `api_key` entries can resolve
/// without mutating the test process environment.
const SET_ENV_VAR: &str = if cfg!(windows) { "USERNAME" } else { "USER" };

/// An environment variable that is never set.
const UNSET_ENV_VAR: &str = "JP_TEST_RESOLVE_UNSET_VAR";

const MODEL: &str = "claude-opus-4-6";
const ACP_SUB_DIR: &str = if cfg!(windows) {
    "C:/accounts/sub"
} else {
    "/accounts/sub"
};
const ACP_SUB2_DIR: &str = if cfg!(windows) {
    "C:/accounts/sub2"
} else {
    "/accounts/sub2"
};

fn anthropic_config(auth: &[&str], api_key_env: &str) -> AnthropicConfig {
    let mut config = jp_config::AppConfig::new_test().providers.llm.anthropic;
    config.auth = auth.iter().map(|s| s.parse().unwrap()).collect();
    config.api_key_env = api_key_env.to_owned().into();
    config
}

fn store_with(profiles: &[(&str, StoredCredential)]) -> StoreDocument {
    let mut document = StoreDocument::default();
    for (name, credential) in profiles {
        document.insert_profile(CATEGORY_LLM, PROVIDER_ANTHROPIC, name, credential.clone());
    }
    document
}

/// A profile that holds a token rather than a Claude Code login.
fn token_profile(token: &str) -> StoredCredential {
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

fn external_profile(directory: &str) -> StoredCredential {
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

fn profile(name: &str) -> AuthEntry {
    AuthEntry::Subscription(Some(name.to_owned()))
}

/// A stored profile as a resolution would report it, at its first generation.
fn selected_profile(name: &str) -> Selected {
    Selected {
        entry: profile(name),
        generation: Some(0),
    }
}

/// An attempt that resolved to `selected`, for driving [`advance`].
fn attempt_on(selected: Selected) -> Attempt {
    Attempt {
        route: Route::Acp(None),
        selected: Some(selected),
        notices: vec![],
        switch: None,
        tried: HashSet::new(),
    }
}

/// The chain entry an attempt landed on.
fn entry_of(attempt: &Attempt) -> Option<AuthEntry> {
    attempt.selected.as_ref().map(|s| s.entry.clone())
}

/// A store backed by memory, so a test can observe what resolution persisted
/// without touching the user's real credentials.
fn memory_store(profiles: &[(&str, StoredCredential)]) -> CredentialStore {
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

/// Read a stored profile back out of the store.
fn stored(store: &CredentialStore, name: &str) -> StoredCredential {
    store
        .load()
        .unwrap()
        .profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC)
        .and_then(|profiles| profiles.get(name))
        .cloned()
        .expect("profile is stored")
}

/// A registered login as a resolution reports it, at the generation the store
/// assigned it.
fn registered(store: &CredentialStore, name: &str) -> Selected {
    Selected {
        entry: profile(name),
        generation: Some(stored(store, name).generation),
    }
}

#[test]
fn acp_subscription_does_not_require_stored_tokens() {
    let config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    let (route, selected, notices) =
        walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(None));
    assert_eq!(selected, Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
    assert_eq!(notices, Vec::<String>::new());
}

/// Only a named entry can select a registered login, so only a named entry
/// opens the store.
#[test]
fn only_named_subscription_entries_need_the_store() {
    assert!(!needs_store(&anthropic_config(
        &["subscription"],
        SET_ENV_VAR
    )));
    assert!(needs_store(&anthropic_config(&["sub:work"], SET_ENV_VAR)));
    assert!(needs_store(&anthropic_config(&["work"], SET_ENV_VAR)));
    assert!(!needs_store(&anthropic_config(&["api_key"], SET_ENV_VAR)));
}

/// A spent ACP subscription falls through to the entry behind it.
///
/// Claude Code owns the login, so there is no stored profile to cool down; only
/// the request's record of what it tried moves the walk past it.
#[test]
fn a_spent_acp_subscription_falls_through_to_the_api_key() {
    let config = anthropic_config(&["subscription", "api_key"], SET_ENV_VAR);
    let spent = attempt_on(Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
    let error = StreamError::subscription_exhausted("spent", None, None);

    let next = advance(&config, None, &spent, &error, MODEL, NOW())
        .expect("the api key behind the subscription can serve the request");

    assert_eq!(entry_of(&next), Some(AuthEntry::ApiKey(None)));
    assert_matches!(next.route, Route::Http(Credential::ApiKey(_)));
}

#[test]
fn acp_rejects_unmapped_subscription_without_paid_fallback() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let error = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "subscription `personal` has no Claude Code login directory; run `jp provider llm auth \
         login anthropic --name personal` to sign in"
    );
    assert_matches!(error, ResolveError::Acp(AcpError::NamedSubscription { name }) if name == "personal");
}

#[test]
fn named_acp_subscription_resolves_without_stored_tokens() {
    let mut config = anthropic_config(&["sub:sub2"], UNSET_ENV_VAR);
    config.acp_config_dirs = BTreeMap::from([
        ("sub".into(), ACP_SUB_DIR.into()),
        ("sub2".into(), ACP_SUB2_DIR.into()),
    ]);
    let (route, selected, notices) =
        walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    // A directory mapping has no stored profile, so no generation to guard.
    assert_eq!(selected, Selected {
        entry: profile("sub2"),
        generation: None,
    });
    assert_eq!(notices, Vec::<String>::new());
}

/// A manual mapping wins over a stored token of the same name: only a Claude
/// Code login can serve the request.
#[test]
fn named_acp_route_preserves_directory_and_ignores_stored_token() {
    let mut config = anthropic_config(&["sub:sub"], UNSET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub".into(), ACP_SUB_DIR.into());
    let attempt = resolve(&config, None, MODEL, NOW()).unwrap();
    assert_matches!(attempt.route, Route::Acp(Some(directory)) if directory == ACP_SUB_DIR);
    assert_eq!(
        attempt.selected,
        Some(Selected {
            entry: profile("sub"),
            generation: None,
        })
    );

    let stored = store_with(&[("sub", token_profile("unused-token"))]);
    let (route, _, _) = walk_chain(&config, Some(&stored), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB_DIR);
}

#[test]
fn bare_acp_name_uses_directory_map_without_a_store() {
    let mut config = anthropic_config(&["sub2"], UNSET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub2".into(), ACP_SUB2_DIR.into());
    let (route, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(selected, Selected {
        entry: profile("sub2"),
        generation: None,
    });
}

#[test]
fn acp_name_matching_an_api_key_is_ambiguous() {
    let mut config = anthropic_config(&["work"], UNSET_ENV_VAR);
    config.api_key_env = ApiKeyEnv::Many(BTreeMap::from([("work".into(), SET_ENV_VAR.into())]));
    config
        .acp_config_dirs
        .insert("work".into(), ACP_SUB_DIR.into());
    assert_matches!(walk_chain(&config, None, MODEL, NOW(), &HashSet::new()), Err(ResolveError::AmbiguousName { name }) if name == "work");
}

#[test]
fn acp_rejects_relative_directory_without_paid_fallback() {
    let mut config = anthropic_config(&["sub:sub2", "api_key"], SET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub2".into(), "relative/sub2".into());
    let error = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(&error, ResolveError::Acp(AcpError::InvalidConfigDirectory { name, directory }) if name == "sub2" && directory == "relative/sub2");
    assert_eq!(
        error.to_string(),
        "providers.llm.anthropic.acp_config_dirs.sub2 must be an absolute path, got \
         \"relative/sub2\""
    );
}

#[test]
fn unnamed_acp_subscription_does_not_pick_a_named_directory() {
    let mut config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub".into(), ACP_SUB_DIR.into());
    let (route, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(None));
    assert_eq!(selected, Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
}

#[test]
fn acp_registered_login_resolves_without_manual_config() {
    let mut config = anthropic_config(&["sub:sub2"], UNSET_ENV_VAR);
    let store = store_with(&[("sub2", external_profile(ACP_SUB2_DIR))]);
    let (route, selected, _) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    // A registered login is a stored profile, so its generation travels with
    // the selection and guards what a failed request records against it.
    assert_eq!(selected, selected_profile("sub2"));
    config.auth = vec![AuthEntry::Named("sub2".into())];
    let (route, selected, _) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(selected, selected_profile("sub2"));
}

#[test]
fn acp_registration_and_manual_mapping_must_agree() {
    let mut config = anthropic_config(&["sub:sub2", "api_key"], SET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub2".into(), ACP_SUB_DIR.into());
    let store = store_with(&[("sub2", external_profile(ACP_SUB2_DIR))]);
    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::Acp(AcpError::ConflictingDirectory { name }) if name == "sub2");
}

#[test]
fn api_entry_before_acp_keeps_its_route() {
    let config = anthropic_config(&["api_key", "subscription"], SET_ENV_VAR);
    let (route, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Http(Credential::ApiKey(_)));
    assert_eq!(selected.entry, AuthEntry::ApiKey(None));
}

#[test]
fn test_needs_relogin_profile_falls_through_with_notice() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let mut profile = external_profile(ACP_SUB_DIR);
    profile.needs_relogin = true;
    let store = store_with(&[("personal", profile)]);

    let (route, _selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();

    assert_matches!(route, Route::Http(Credential::ApiKey(_)));
    assert_eq!(notices, vec![
        "skipping subscription:personal needs re-login; run `jp provider llm auth login anthropic \
         --name personal`"
            .to_owned()
    ]);
}

#[test]
fn test_cooldown_scoped_to_model_family() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let mut profile = external_profile(ACP_SUB_DIR);
    profile
        .cooldowns
        .insert("opus".to_owned(), datetime!(2026-07-03 13:00:00 Z));
    let store = store_with(&[("personal", profile)]);

    // An Opus request skips the cooling-down profile.
    let (route, _selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(route, Route::Http(Credential::ApiKey(_)));
    assert!(notices[0].contains("cooling down"), "{notices:?}");

    // A Haiku request on the same account resolves the profile.
    let (route, _selected, notices) = walk_chain(
        &config,
        Some(&store),
        "claude-haiku-4-5",
        NOW(),
        &HashSet::new(),
    )
    .unwrap();
    assert_matches!(route, Route::Acp(Some(directory)) if directory == ACP_SUB_DIR);
    assert_eq!(notices, [] as [String; 0]);
}

#[test]
fn test_default_chain_missing_env_reports_missing_env() {
    // Same failure shape as before credential chains existed.
    let config = anthropic_config(&["api_key"], UNSET_ENV_VAR);

    let error = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::MissingEnv(var) if var == UNSET_ENV_VAR);
}

#[test]
fn test_multi_entry_chain_exhaustion_lists_reasons() {
    let config = anthropic_config(&["subscription:personal", "api_key"], UNSET_ENV_VAR);
    let mut profile = external_profile(ACP_SUB_DIR);
    profile.needs_relogin = true;
    let store = store_with(&[("personal", profile)]);

    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::ChainExhausted { reasons } if reasons.len() == 2);
}

#[test]
fn test_switch_notice_names_both_credentials_and_the_reason() {
    let exhausted = StreamError::subscription_exhausted("spent", None, None);
    assert_eq!(
        switch_notice(&exhausted, &profile("personal"), Some(&profile("work"))),
        "subscription (personal) limit reached, continuing with subscription (work)"
    );

    // Falling through to the API key names it as written in the chain, so the
    // notice doubles as the audit trail for entering paid billing.
    assert_eq!(
        switch_notice(
            &exhausted,
            &profile("personal"),
            Some(&AuthEntry::ApiKey(None))
        ),
        "subscription (personal) limit reached, continuing with api key"
    );

    // A refused credential is a different reason: nothing was spent.
    let rejected = StreamError::auth_rejected("revoked");
    assert_eq!(
        switch_notice(
            &rejected,
            &profile("personal"),
            Some(&AuthEntry::ApiKey(None))
        ),
        "subscription (personal) rejected, continuing with api key"
    );

    // Billing exhaustion on a per-token account is neither of the above.
    let billing = StreamError::new(StreamErrorKind::InsufficientQuota, "no credit");
    assert_eq!(
        switch_notice(&billing, &AuthEntry::ApiKey(None), None),
        "api key quota exhausted, no more alternatives, aborting"
    );
}

/// A one-entry `api_key` chain has nothing to advance to.
#[test]
fn test_advance_from_api_key_is_terminal() {
    let config = anthropic_config(&["api_key"], SET_ENV_VAR);
    let error = StreamError::new(StreamErrorKind::InsufficientQuota, "no credit");
    let spent = attempt_on(Selected {
        entry: AuthEntry::ApiKey(None),
        generation: None,
    });

    assert!(advance(&config, None, &spent, &error, MODEL, NOW()).is_none());
}

/// A refused API key falls through to a login listed behind it.
///
/// An `api_key` has no stored profile to cool down, so nothing the store holds
/// can move resolution off it.
/// Without the request's own record of what it has already tried, the chain
/// re-resolves the dead key and the request ends there, with a usable
/// subscription sitting untouched behind it.
#[test]
fn test_a_refused_api_key_falls_through_to_a_profile() {
    let config = anthropic_config(&["api_key", "subscription:personal"], SET_ENV_VAR);
    let store = memory_store(&[("personal", external_profile(ACP_SUB_DIR))]);
    let spent = attempt_on(Selected {
        entry: AuthEntry::ApiKey(None),
        generation: None,
    });

    let next = advance(
        &config,
        Some(&store),
        &spent,
        &StreamError::auth_rejected("revoked key"),
        MODEL,
        NOW(),
    )
    .expect("the login behind the key can serve the request");

    assert_eq!(entry_of(&next), Some(profile("personal")));
    assert_matches!(next.route, Route::Acp(Some(directory)) if directory == ACP_SUB_DIR);
    assert_eq!(
        next.switch.as_deref().unwrap(),
        "api key rejected, continuing with subscription (personal)"
    );
}

/// An entry already tried is not offered again, even when the store write that
/// would have moved resolution off it failed.
///
/// The in-memory record is what makes a best-effort store write safe to lose.
#[test]
fn test_an_entry_is_tried_once_per_request() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", external_profile(ACP_SUB_DIR)),
        ("work", external_profile(ACP_SUB2_DIR)),
    ]);

    // Neither failure records anything: `advance` is handed an attempt whose
    // generation no longer matches, so both writes are dropped.
    let mut spent = attempt_on(Selected {
        entry: profile("personal"),
        generation: Some(99),
    });
    let error = StreamError::auth_rejected("refused");

    spent = advance(&config, Some(&store), &spent, &error, MODEL, NOW())
        .expect("the second login is usable");
    assert_eq!(entry_of(&spent), Some(profile("work")));

    // Both entries have now been tried, so the chain is out even though the
    // store never recorded a reason to skip either.
    assert!(advance(&config, Some(&store), &spent, &error, MODEL, NOW()).is_none());

    assert!(
        !stored(&store, "personal").needs_relogin,
        "a superseded write must not land"
    );
}

#[test]
fn acp_advance_shares_scoped_cooldowns_and_explicit_api_fallback() {
    let config = anthropic_config(&["sub:sub", "sub:sub2", "api_key"], SET_ENV_VAR);
    let store = memory_store(&[
        ("sub", external_profile(ACP_SUB_DIR)),
        ("sub2", external_profile(ACP_SUB2_DIR)),
    ]);
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error =
        StreamError::subscription_exhausted("spent", Some(reset), Some("seven_day_opus".into()));
    let spent = attempt_on(registered(&store, "sub"));
    let next = advance(&config, Some(&store), &spent, &error, MODEL, NOW()).unwrap();
    assert_eq!(next.selected, Some(registered(&store, "sub2")));
    assert_matches!(&next.route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(
        next.switch.as_deref().unwrap(),
        "subscription (sub) limit reached, continuing with subscription (sub2)"
    );
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("seven_day_opus".into(), reset)])
    );

    // The cooldown is scoped to the Opus family, so a Haiku request on the
    // same account still resolves the login that was spent for Opus.
    assert_eq!(
        resolve(&config, Some(&store), "claude-haiku-4-5", NOW())
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
    let next = advance(&config, Some(&store), &next, &error, MODEL, NOW()).unwrap();
    assert_eq!(
        next.selected,
        Some(Selected {
            entry: AuthEntry::ApiKey(None),
            generation: None,
        })
    );
    assert_matches!(next.route, Route::Http(Credential::ApiKey(_)));
    assert_eq!(
        resolve(&config, Some(&store), MODEL, reset)
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
}

/// The last entry in the chain has nothing to fall to, so the failure stays
/// terminal.
/// The cooldown is still recorded, so the next invocation starts from an
/// accurate picture instead of rediscovering the exhaustion.
#[test]
fn acp_exhaustion_without_an_api_entry_is_terminal() {
    let config = anthropic_config(&["sub:sub"], SET_ENV_VAR);
    let store = memory_store(&[("sub", external_profile(ACP_SUB_DIR))]);
    let error = StreamError::subscription_exhausted("spent", None, None);
    let spent = attempt_on(registered(&store, "sub"));
    assert!(advance(&config, Some(&store), &spent, &error, MODEL, NOW()).is_none());
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("account".into(), datetime!(2026-07-03 12:30:00 Z))])
    );
    assert_matches!(
        resolve(&config, Some(&store), MODEL, NOW()),
        Err(ResolveError::ChainExhausted { .. })
    );
}

/// A refused login is marked for re-login rather than cooled down: no allowance
/// was spent, and waiting cannot help.
#[test]
fn test_advance_marks_refused_credential_for_relogin() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", external_profile(ACP_SUB_DIR)),
        ("work", external_profile(ACP_SUB2_DIR)),
    ]);

    let next = advance(
        &config,
        Some(&store),
        &attempt_on(selected_profile("personal")),
        &StreamError::auth_rejected("OAuth token has been revoked"),
        MODEL,
        NOW(),
    )
    .expect("the chain has a second login to fall to");

    assert_eq!(entry_of(&next), Some(profile("work")));
    assert_eq!(
        next.switch.as_deref().unwrap(),
        "subscription (personal) rejected, continuing with subscription (work)"
    );

    let spent = stored(&store, "personal");
    assert!(spent.needs_relogin);
    assert!(spent.cooldowns.is_empty());
}

/// Quota headers as they arrive on a response that *succeeded* while the
/// subscription window was already spent: paid extra usage served it.
fn spent_window_limits() -> UnifiedRateLimit {
    UnifiedRateLimit {
        status: Some("rejected".to_owned()),
        representative_claim: Some("seven_day".to_owned()),
        // 4 hours after `NOW`.
        reset: Some(1_783_094_400),
        overage_status: Some("allowed".to_owned()),
        ..UnifiedRateLimit::default()
    }
}

/// A successful response can report a spent allowance, which is the only
/// warning JP gets before extra usage starts billing.
///
/// Recording the cooldown is what makes the *next* request move off the profile
/// rather than silently spending money on it again.
#[test]
fn test_spent_window_on_a_successful_response_records_a_cooldown() {
    let store = memory_store(&[("personal", external_profile(ACP_SUB_DIR))]);
    let watch = QuotaWatch::new(Some(&store), Some(&selected_profile("personal")));

    let notices = watch.observe(&spent_window_limits(), NOW());

    assert_eq!(notices, vec![
        "weekly limit spent; this request was billed as extra usage".to_owned()
    ]);

    let spent = stored(&store, "personal");
    assert_eq!(
        spent.cooldowns.get("seven_day"),
        Some(&datetime!(2026-07-03 16:00:00 Z)),
        "the reported reset is recorded verbatim"
    );

    // The next resolution moves off the profile on its own.
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let after = resolve(&config, Some(&store), MODEL, NOW()).unwrap();
    assert_eq!(entry_of(&after), Some(AuthEntry::ApiKey(None)));
}

/// An `api_key` request has no stored profile, so there is nothing to record
/// against; the notice still tells the user what happened.
#[test]
fn test_spent_window_without_a_profile_records_nothing() {
    let store = memory_store(&[("personal", external_profile(ACP_SUB_DIR))]);
    let watch = QuotaWatch::new(
        Some(&store),
        Some(&Selected {
            entry: AuthEntry::ApiKey(None),
            generation: None,
        }),
    );

    let notices = watch.observe(&spent_window_limits(), NOW());
    assert_eq!(notices.len(), 1);

    assert!(
        stored(&store, "personal").cooldowns.is_empty(),
        "an api_key request must not record against an unrelated profile"
    );
}

/// A window that crossed a warning threshold is surfaced, and nothing is
/// recorded: the allowance is not spent yet.
#[test]
fn test_warning_threshold_is_surfaced_without_recording() {
    let store = memory_store(&[("personal", external_profile(ACP_SUB_DIR))]);
    let watch = QuotaWatch::new(Some(&store), Some(&selected_profile("personal")));

    let limits = UnifiedRateLimit {
        status: Some("allowed_warning".to_owned()),
        windows: vec![WindowUtilization {
            claim: "seven_day".to_owned(),
            utilization: Some(0.82),
            reset: Some(1_783_094_400),
            surpassed_threshold: Some(0.75),
        }],
        ..UnifiedRateLimit::default()
    };

    let notices = watch.observe(&limits, NOW());
    assert_eq!(notices, vec![
        "weekly limit 82% used, resets 2026-07-03 16:00 UTC".to_owned()
    ]);

    assert!(
        stored(&store, "personal").cooldowns.is_empty(),
        "a warning is not an exhausted window"
    );
}

/// A warning threshold stays crossed on every response until the window resets,
/// so a provider reports it once rather than on every request of a turn.
///
/// A new threshold is new information and is reported again; a spent window is
/// reported on every request, since each one is billed.
#[test]
fn test_notices_for_a_standing_condition_are_reported_once() {
    let seen = SeenNotices::default();
    let watch = || QuotaWatch::new(None, None).with_seen(seen.clone());

    let warning = |utilization, threshold| UnifiedRateLimit {
        status: Some("allowed_warning".to_owned()),
        windows: vec![WindowUtilization {
            claim: "seven_day".to_owned(),
            utilization: Some(utilization),
            reset: None,
            surpassed_threshold: Some(threshold),
        }],
        ..UnifiedRateLimit::default()
    };

    assert_eq!(watch().observe(&warning(0.80, 0.75), NOW()), vec![
        "weekly limit 80% used".to_owned()
    ]);

    // Same threshold on a later request, one point further along.
    assert_eq!(watch().observe(&warning(0.81, 0.75), NOW()), [] as [String;
        0]);

    // A higher threshold is worth hearing about.
    assert_eq!(watch().observe(&warning(0.91, 0.9), NOW()), vec![
        "weekly limit 91% used".to_owned()
    ]);

    assert_eq!(watch().observe(&spent_window_limits(), NOW()).len(), 1);
    assert_eq!(watch().observe(&spent_window_limits(), NOW()).len(), 1);
}

/// A skip restates a standing condition and is reported once per provider; a
/// switch is an event and is reported every time it happens.
#[test]
fn test_skip_notices_are_reported_once_and_switches_always() {
    let seen = SeenNotices::default();
    let attempt = || Attempt {
        notices: vec!["skipping api_key: environment variable X is not set".to_owned()],
        switch: Some("credential rejected (work) \u{2014} continuing with personal".to_owned()),
        ..attempt_on(selected_profile("personal"))
    };

    assert_eq!(attempt().take_notices(&seen), [
        "skipping api_key: environment variable X is not set",
        "credential rejected (work) \u{2014} continuing with personal",
    ]);
    assert_eq!(attempt().take_notices(&seen), ["credential rejected \
                                                (work) \u{2014} \
                                                continuing with personal"]);
}

/// A response with no quota headers at all (an API key account, or a provider
/// that stopped sending them) says nothing and changes nothing.
#[test]
fn test_response_without_quota_headers_is_silent() {
    let store = memory_store(&[("personal", external_profile(ACP_SUB_DIR))]);
    let watch = QuotaWatch::new(Some(&store), Some(&selected_profile("personal")));

    assert_eq!(watch.observe(&UnifiedRateLimit::default(), NOW()), []
        as [String; 0]);
    assert!(stored(&store, "personal").cooldowns.is_empty());
}
