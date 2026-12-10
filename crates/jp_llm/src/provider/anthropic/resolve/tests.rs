#[path = "test_support.rs"]
pub(crate) mod test_support;

use std::collections::BTreeMap;

use assert_matches::assert_matches;
use datetime_literal::datetime;
use jp_config::types::api_key_env::ApiKeyEnv;
use test_log::test;

use self::test_support::{
    MODEL, NOW, SET_ENV_VAR, anthropic_config, entry_of, memory_store, profile, selected_profile,
    stored, token_profile,
};
use super::*;
use crate::StreamErrorKind;

/// An environment variable that is never set.
const UNSET_ENV_VAR: &str = "JP_TEST_RESOLVE_UNSET_VAR";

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

fn store_with(profiles: &[(&str, StoredCredential)]) -> StoreDocument {
    let mut document = StoreDocument::default();
    for (name, credential) in profiles {
        document.insert_profile(CATEGORY_LLM, PROVIDER_ANTHROPIC, name, credential.clone());
    }
    document
}

fn oauth_profile(access_token: &str, expires_at: DateTime<Utc>) -> StoredCredential {
    StoredCredential {
        secret: CredentialSecret::Oauth {
            access_token: access_token.to_owned(),
            refresh_token: "rt".to_owned(),
            expires_at,
        },
        account_id: Some("uuid-2".to_owned()),
        email: None,
        cooldowns: BTreeMap::new(),
        needs_relogin: false,
        generation: 0,
    }
}

/// An attempt that resolved to `selected`, for driving [`advance`].
fn attempt_on(selected: Selected) -> Attempt {
    Attempt {
        route: Route::Http(Credential::Bearer("resolved".to_owned())),
        selected: Some(selected),
        notices: vec![],
        switches: vec![],
        tried: HashSet::new(),
    }
}

fn switch_texts(attempt: &Attempt) -> Vec<&str> {
    attempt
        .switches
        .iter()
        .map(|switch| switch.text.as_str())
        .collect()
}

/// The credential a walk landed on, failing the test if it needs a refresh.
fn ready(landing: Landing) -> Credential {
    match landing {
        Landing::Ready(credential) => credential,
        Landing::Acp(_) => panic!("expected an explicit direct subscription flow"),
        Landing::Stale { profile, .. } => {
            panic!("subscription:{profile} unexpectedly needs a refresh")
        }
    }
}

#[test]
fn acp_subscription_does_not_require_stored_tokens() {
    let mut config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let (landing, selected, notices) =
        walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(None));
    assert_eq!(selected, Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
    assert_eq!(notices, Vec::<Skip>::new());
}

/// A spent ACP subscription falls through to the entry behind it.
///
/// Claude Code owns the login, so there is no stored profile to cool down; only
/// the request's record of what it tried moves the walk past it.
#[test(tokio::test)]
async fn a_spent_acp_subscription_falls_through_to_the_api_key() {
    let mut config = anthropic_config(&["subscription", "api_key"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let spent = attempt_on(Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
    let error = StreamError::subscription_exhausted("spent", None, None);

    let next = advance(&config, None, &spent, &error, MODEL, NOW())
        .await
        .expect("the api key behind the subscription can serve the request");

    assert_eq!(entry_of(&next), Some(AuthEntry::ApiKey(None)));
    assert_matches!(next.route, Route::Http(Credential::ApiKey(_)));
}

#[test]
fn acp_rejects_unmapped_subscription_without_paid_fallback() {
    let mut config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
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
    config.subscription_flow = SubscriptionFlow::Acp;
    config.acp_config_dirs = BTreeMap::from([
        ("sub".into(), ACP_SUB_DIR.into()),
        ("sub2".into(), ACP_SUB2_DIR.into()),
    ]);
    assert!(needs_store(&config));
    let (landing, selected, notices) =
        walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    // A directory mapping has no stored profile, so no generation to guard.
    assert_eq!(selected, Selected {
        entry: profile("sub2"),
        generation: None,
    });
    assert_eq!(notices, Vec::<Skip>::new());
}

#[test(tokio::test)]
async fn named_acp_route_preserves_directory_and_ignores_stored_token() {
    let mut config = anthropic_config(&["sub:sub"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    config
        .acp_config_dirs
        .insert("sub".into(), ACP_SUB_DIR.into());
    let attempt = resolve(&config, None, MODEL, NOW()).await.unwrap();
    assert_matches!(attempt.route, Route::Acp(Some(directory)) if directory == ACP_SUB_DIR);
    assert_eq!(
        attempt.selected,
        Some(Selected {
            entry: profile("sub"),
            generation: None,
        })
    );

    let stored = store_with(&[("sub", token_profile("unused-token"))]);
    let (landing, _, _) =
        walk_chain(&config, Some(&stored), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(Some(directory)) if directory == ACP_SUB_DIR);
}

#[test]
fn bare_acp_name_uses_directory_map_without_a_store() {
    let mut config = anthropic_config(&["sub2"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    config
        .acp_config_dirs
        .insert("sub2".into(), ACP_SUB2_DIR.into());
    assert!(needs_store(&config));
    let (landing, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(selected, Selected {
        entry: profile("sub2"),
        generation: None,
    });
}

#[test]
fn acp_name_matching_an_api_key_is_ambiguous() {
    let mut config = anthropic_config(&["work"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    config.api_key_env = ApiKeyEnv::Many(BTreeMap::from([("work".into(), SET_ENV_VAR.into())]));
    config
        .acp_config_dirs
        .insert("work".into(), ACP_SUB_DIR.into());
    assert_matches!(walk_chain(&config, None, MODEL, NOW(), &HashSet::new()), Err(ResolveError::AmbiguousName { name }) if name == "work");
}

#[test]
fn acp_rejects_relative_directory_without_paid_fallback() {
    let mut config = anthropic_config(&["sub:sub2", "api_key"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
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
    config.subscription_flow = SubscriptionFlow::Acp;
    config
        .acp_config_dirs
        .insert("sub".into(), ACP_SUB_DIR.into());
    let (landing, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(None));
    assert_eq!(selected, Selected {
        entry: AuthEntry::Subscription(None),
        generation: None,
    });
}

#[test]
fn direct_subscription_ignores_acp_directories() {
    let mut config = anthropic_config(&["sub:sub2"], UNSET_ENV_VAR);
    config
        .acp_config_dirs
        .insert("sub2".into(), ACP_SUB2_DIR.into());
    let store = store_with(&[("sub2", token_profile("direct-token"))]);
    let (landing, _, _) = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_eq!(ready(landing), Credential::Bearer("direct-token".into()));
}

#[test]
fn acp_registered_login_resolves_without_manual_config() {
    let mut config = anthropic_config(&["sub:sub2"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let mut credential = token_profile("unused");
    credential.secret = CredentialSecret::External {
        directory: ACP_SUB2_DIR.into(),
    };
    let store = store_with(&[("sub2", credential)]);
    assert!(needs_store(&config));
    let (landing, selected, _) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    // A registered login is a stored profile, so its generation travels with
    // the selection and guards what a failed request records against it.
    assert_eq!(selected, selected_profile("sub2"));
    config.auth = vec![AuthEntry::Named("sub2".into())];
    let (landing, selected, _) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(selected, selected_profile("sub2"));
}

#[test]
fn acp_registration_and_manual_mapping_must_agree() {
    let mut config = anthropic_config(&["sub:sub2", "api_key"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    config
        .acp_config_dirs
        .insert("sub2".into(), ACP_SUB_DIR.into());
    let mut credential = token_profile("unused");
    credential.secret = CredentialSecret::External {
        directory: ACP_SUB2_DIR.into(),
    };
    let store = store_with(&[("sub2", credential)]);
    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::Acp(AcpError::ConflictingDirectory { name }) if name == "sub2");
}

#[test]
fn direct_flow_cannot_use_a_registered_runtime_login() {
    let config = anthropic_config(&["sub:sub2", "api_key"], SET_ENV_VAR);
    let mut credential = token_profile("unused");
    credential.secret = CredentialSecret::External {
        directory: ACP_SUB2_DIR.into(),
    };
    let store = store_with(&[("sub2", credential)]);
    assert_matches!(walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()), Err(ResolveError::ExternalCredential { name }) if name == "sub2");
}

#[test]
fn api_entry_before_acp_keeps_its_route() {
    let mut config = anthropic_config(&["api_key", "subscription"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let (landing, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Ready(Credential::ApiKey(_)));
    assert_eq!(selected.entry, AuthEntry::ApiKey(None));
}

#[test]
fn test_named_profile_resolves_to_bearer() {
    let config = anthropic_config(&["subscription:personal"], UNSET_ENV_VAR);
    let store = store_with(&[("personal", token_profile("sk-ant-token"))]);

    let (landing, _selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();

    assert_eq!(
        ready(landing),
        Credential::Bearer("sk-ant-token".to_owned())
    );
    assert_eq!(notices, Vec::<Skip>::new());
}

#[test]
fn test_bare_profile_resolves_sole_profile() {
    let config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    let store = store_with(&[("personal", token_profile("sk-ant-token"))]);

    let (landing, ..) = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_eq!(
        ready(landing),
        Credential::Bearer("sk-ant-token".to_owned())
    );
}

#[test]
fn test_bare_profile_with_zero_profiles_is_error() {
    let config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    let store = store_with(&[]);

    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::NoProfiles);
}

#[test]
fn test_bare_profile_with_multiple_profiles_is_error() {
    let config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    let store = store_with(&[
        ("personal", token_profile("sk-a")),
        ("work", token_profile("sk-b")),
    ]);

    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(
        error,
        ResolveError::AmbiguousProfile { names } if names == vec!["personal", "work"]
    );
}

/// Every chain entry an error tells the user to write has to parse, or
/// following the advice produces another configuration error.
#[test]
fn test_every_suggested_entry_parses() {
    for error in [
        ResolveError::UnknownProfile {
            name: "work".to_owned(),
        },
        ResolveError::NoProfiles,
        ResolveError::AmbiguousProfile {
            names: vec!["personal".to_owned(), "work".to_owned()],
        },
    ] {
        let message = error.to_string();
        let suggested: Vec<_> = message
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|quoted| quoted.starts_with("subscription"))
            .map(|quoted| quoted.replace("<name>", "work"))
            .collect();

        assert!(!suggested.is_empty(), "{message}");
        for entry in suggested {
            assert_matches!(
                entry.parse::<AuthEntry>(),
                Ok(AuthEntry::Subscription(_)),
                "{message}"
            );
        }
    }
}

#[test]
fn test_unknown_profile_is_error_even_with_later_entries() {
    // A chain entry naming a nonexistent profile is a config-shaped
    // mistake, not a skippable state: it fails even though `api_key`
    // could resolve.
    let config = anthropic_config(&["subscription:missing", "api_key"], SET_ENV_VAR);
    let store = store_with(&[("personal", token_profile("sk-a"))]);

    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::UnknownProfile { name } if name == "missing");
}

#[test]
fn test_needs_relogin_profile_falls_through_with_notice() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let mut profile = token_profile("sk-a");
    profile.needs_relogin = true;
    let store = store_with(&[("personal", profile)]);

    let (landing, _selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();

    assert_matches!(ready(landing), Credential::ApiKey(_));
    assert_eq!(notices.len(), 1);
    assert!(notices[0].reason.contains("needs re-login"), "{notices:?}");
}

#[test]
fn test_cooldown_scoped_to_model_family() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let mut profile = token_profile("sk-a");
    profile
        .cooldowns
        .insert("opus".to_owned(), datetime!(2026-07-03 13:00:00 Z));
    let store = store_with(&[("personal", profile)]);

    // An Opus request skips the cooling-down profile.
    let (landing, _selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(ready(landing), Credential::ApiKey(_));
    assert_eq!(
        notices[0].cooldown_until,
        Some(datetime!(2026-07-03 13:00:00 Z)),
        "{notices:?}"
    );

    // A Haiku request on the same account resolves the profile.
    let (landing, _selected, notices) = walk_chain(
        &config,
        Some(&store),
        "claude-haiku-4-5",
        NOW(),
        &HashSet::new(),
    )
    .unwrap();
    assert_eq!(ready(landing), Credential::Bearer("sk-a".to_owned()));
    assert_eq!(notices, Vec::<Skip>::new());
}

/// An expired access token is not a dead credential: resolution refreshes it in
/// place, so the walk reports it as stale rather than falling past it.
#[test]
fn test_expired_oauth_token_is_stale_rather_than_skipped() {
    let config = anthropic_config(&["subscription:personal", "api_key"], SET_ENV_VAR);
    let store = store_with(&[(
        "personal",
        oauth_profile("at", datetime!(2026-07-03 11:00:00 Z)),
    )]);

    let (landing, selected, notices) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();

    assert_matches!(landing, Landing::Stale { profile, refresh_token }
        if profile == "personal" && refresh_token == "rt");
    assert_eq!(selected.entry, profile("personal"));
    assert!(notices.is_empty(), "{notices:?}");
}

/// A token inside the refresh window is refreshed early, so it cannot expire
/// between being resolved and being used.
#[test]
fn test_token_expiring_within_the_buffer_is_stale() {
    let config = anthropic_config(&["subscription:personal"], UNSET_ENV_VAR);
    let store = store_with(&[(
        "personal",
        // Two minutes out, inside the five-minute buffer.
        oauth_profile("at", datetime!(2026-07-03 12:02:00 Z)),
    )]);

    let (landing, ..) = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_matches!(landing, Landing::Stale { .. });
}

#[test]
fn test_live_oauth_token_resolves() {
    let config = anthropic_config(&["subscription:personal"], UNSET_ENV_VAR);
    let store = store_with(&[(
        "personal",
        oauth_profile("at", datetime!(2026-07-03 13:00:00 Z)),
    )]);

    let (landing, ..) = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_eq!(ready(landing), Credential::Bearer("at".to_owned()));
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
    let mut profile = token_profile("sk-a");
    profile.needs_relogin = true;
    let store = store_with(&[("personal", profile)]);

    let error = walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap_err();
    assert_matches!(error, ResolveError::ChainExhausted { reasons } if reasons.len() == 2);
}

#[test]
fn test_selected_entry_names_the_resolved_profile() {
    // A bare `subscription` entry reports the profile it resolved to, so a log
    // line or a switch notice names a concrete credential rather than the
    // ambiguous chain entry the user wrote.
    let config = anthropic_config(&["subscription"], UNSET_ENV_VAR);
    let store = store_with(&[("personal", token_profile("sk-a"))]);

    let (_, selected, _) =
        walk_chain(&config, Some(&store), MODEL, NOW(), &HashSet::new()).unwrap();
    assert_eq!(
        selected.entry,
        AuthEntry::Subscription(Some("personal".to_owned()))
    );

    // An `api_key` entry reports itself.
    let config = anthropic_config(&["api_key"], SET_ENV_VAR);
    let (_, selected, _) = walk_chain(&config, None, MODEL, NOW(), &HashSet::new()).unwrap();
    assert_eq!(selected.entry, AuthEntry::ApiKey(None));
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
#[test(tokio::test)]
async fn test_advance_from_api_key_is_terminal() {
    let config = anthropic_config(&["api_key"], SET_ENV_VAR);
    let error = StreamError::new(StreamErrorKind::InsufficientQuota, "no credit");
    let spent = attempt_on(Selected {
        entry: AuthEntry::ApiKey(None),
        generation: None,
    });

    assert!(
        advance(&config, None, &spent, &error, MODEL, NOW())
            .await
            .is_none()
    );
}

/// A refused API key falls through to a profile listed behind it.
///
/// An `api_key` has no stored profile to cool down, so nothing the store holds
/// can move resolution off it.
/// Without the request's own record of what it has already tried, the chain
/// re-resolves the dead key and the request ends there, with a usable
/// subscription sitting untouched behind it.
#[test(tokio::test)]
async fn test_a_refused_api_key_falls_through_to_a_profile() {
    let config = anthropic_config(&["api_key", "subscription:personal"], SET_ENV_VAR);
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);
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
    .await
    .expect("the profile behind the key can serve the request");

    assert_eq!(entry_of(&next), Some(profile("personal")));
    assert_matches!(&next.route, Route::Http(Credential::Bearer(token)) if token == "sk-personal");
    assert_eq!(switch_texts(&next), vec![
        "api key rejected, continuing with subscription (personal)"
    ]);
}

/// An entry already tried is not offered again, even when the store write that
/// would have moved resolution off it failed.
///
/// The in-memory record is what makes a best-effort store write safe to lose.
#[test(tokio::test)]
async fn test_an_entry_is_tried_once_per_request() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", token_profile("sk-personal")),
        ("work", token_profile("sk-work")),
    ]);

    // Neither failure records anything: `advance` is handed an attempt whose
    // generation no longer matches, so both writes are dropped.
    let mut spent = attempt_on(Selected {
        entry: profile("personal"),
        generation: Some(99),
    });
    let error = StreamError::auth_rejected("refused");

    spent = advance(&config, Some(&store), &spent, &error, MODEL, NOW())
        .await
        .expect("the second profile is usable");
    assert_eq!(entry_of(&spent), Some(profile("work")));

    // Both entries have now been tried, so the chain is out even though the
    // store never recorded a reason to skip either.
    assert!(
        advance(&config, Some(&store), &spent, &error, MODEL, NOW())
            .await
            .is_none()
    );

    let document = store.load().unwrap();
    let profiles = document.profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC).unwrap();
    assert!(
        !profiles["personal"].needs_relogin,
        "a superseded write must not land"
    );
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

/// A registered login as a resolution reports it, at the generation the store
/// assigned it.
fn registered(store: &CredentialStore, name: &str) -> Selected {
    Selected {
        entry: profile(name),
        generation: Some(stored(store, name).generation),
    }
}

#[test(tokio::test)]
async fn acp_advance_shares_scoped_cooldowns_and_explicit_api_fallback() {
    let mut config = anthropic_config(&["sub:sub", "sub:sub2", "api_key"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let store = memory_store(&[
        ("sub", external_profile(ACP_SUB_DIR)),
        ("sub2", external_profile(ACP_SUB2_DIR)),
    ]);
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error =
        StreamError::subscription_exhausted("spent", Some(reset), Some("seven_day_opus".into()));
    let spent = attempt_on(registered(&store, "sub"));
    let next = advance(&config, Some(&store), &spent, &error, MODEL, NOW())
        .await
        .unwrap();
    assert_eq!(next.selected, Some(registered(&store, "sub2")));
    assert_matches!(&next.route, Route::Acp(Some(directory)) if directory == ACP_SUB2_DIR);
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("seven_day_opus".into(), reset)])
    );
    assert_eq!(
        resolve(&config, Some(&store), "claude-haiku-4-5", NOW())
            .await
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
    let next = advance(&config, Some(&store), &next, &error, MODEL, NOW())
        .await
        .unwrap();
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
            .await
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
}

/// Claude Code reports a spent Fable allowance as `seven_day_overage_included`.
/// The rejected model is cooled down on that login, so the switch to the next
/// login persists across rebuilt requests while the original login keeps
/// serving other models.
#[test(tokio::test)]
async fn acp_spent_overage_window_switches_to_the_next_login() {
    let mut config = anthropic_config(&["sub:sub", "sub:sub2"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let store = memory_store(&[
        ("sub", external_profile(ACP_SUB_DIR)),
        ("sub2", external_profile(ACP_SUB2_DIR)),
    ]);
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error = StreamError::subscription_exhausted(
        "spent",
        Some(reset),
        Some("seven_day_overage_included".into()),
    );

    let next = advance(
        &config,
        Some(&store),
        &attempt_on(registered(&store, "sub")),
        &error,
        "claude-fable-5-2",
        NOW(),
    )
    .await
    .unwrap();

    assert_eq!(next.selected, Some(registered(&store, "sub2")));
    assert!(switch_persists(
        &config,
        Some(&store),
        &next,
        "claude-fable-5-2",
        NOW()
    ));
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("claude-fable-5-2".into(), reset)])
    );
    assert_eq!(
        resolve(&config, Some(&store), "claude-haiku-5-5", NOW())
            .await
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
}

/// A rejection proves the login cannot serve the rejected model even under an
/// unrecognized window name, so the recorded cooldown covers that model and the
/// switch persists across rebuilt requests.
/// The cooldown covers only that model, since the unrecognized window may be
/// scoped to a single model family.
#[test(tokio::test)]
async fn acp_rejection_under_an_unknown_window_cools_down_the_rejected_model() {
    let mut config = anthropic_config(&["sub:sub", "sub:sub2"], UNSET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let store = memory_store(&[
        ("sub", external_profile(ACP_SUB_DIR)),
        ("sub2", external_profile(ACP_SUB2_DIR)),
    ]);
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error = StreamError::subscription_exhausted(
        "spent",
        Some(reset),
        Some("seven_day_unheard_of".into()),
    );

    let next = advance(
        &config,
        Some(&store),
        &attempt_on(registered(&store, "sub")),
        &error,
        "claude-fable-5-2",
        NOW(),
    )
    .await
    .unwrap();

    assert_eq!(next.selected, Some(registered(&store, "sub2")));
    assert!(switch_persists(
        &config,
        Some(&store),
        &next,
        "claude-fable-5-2",
        NOW()
    ));
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("claude-fable-5-2".into(), reset)])
    );
    assert_eq!(
        resolve(&config, Some(&store), "claude-haiku-5-5", NOW())
            .await
            .unwrap()
            .selected,
        Some(registered(&store, "sub"))
    );
}

/// A request with an empty model name (such as listing models) keeps the
/// reported scope, since there is no rejected model to narrow it to.
#[test(tokio::test)]
async fn test_rejection_without_a_model_keeps_the_reported_scope() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", token_profile("sk-personal")),
        ("work", token_profile("sk-work")),
    ]);
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error = StreamError::subscription_exhausted(
        "spent",
        Some(reset),
        Some("seven_day_opus".to_owned()),
    );

    advance(
        &config,
        Some(&store),
        &attempt_on(selected_profile("personal")),
        &error,
        "",
        NOW(),
    )
    .await
    .unwrap();

    assert_eq!(
        stored(&store, "personal").cooldowns,
        BTreeMap::from([("seven_day_opus".into(), reset)])
    );
    let haiku = resolve(&config, Some(&store), "claude-haiku-4-5", NOW())
        .await
        .unwrap();
    assert_eq!(entry_of(&haiku), Some(profile("personal")));
}

#[test(tokio::test)]
async fn acp_exhaustion_without_an_api_entry_is_terminal() {
    let mut config = anthropic_config(&["sub:sub"], SET_ENV_VAR);
    config.subscription_flow = SubscriptionFlow::Acp;
    let store = memory_store(&[("sub", external_profile(ACP_SUB_DIR))]);
    let error = StreamError::subscription_exhausted("spent", None, None);
    let spent = attempt_on(registered(&store, "sub"));
    assert!(
        advance(&config, Some(&store), &spent, &error, MODEL, NOW())
            .await
            .is_none()
    );
    assert_eq!(
        stored(&store, "sub").cooldowns,
        BTreeMap::from([("account".into(), datetime!(2026-07-03 12:30:00 Z))])
    );
    assert_matches!(
        resolve(&config, Some(&store), MODEL, NOW()).await,
        Err(ResolveError::ChainExhausted { .. })
    );
}

/// Exhausting the active profile records a cooldown scoped to what the provider
/// reported, and lands on the next chain entry.
///
/// The recorded cooldown is the mechanism rather than a side effect: it is what
/// makes the *next* resolution skip the spent profile, so a mid-turn switch and
/// a fresh invocation share one code path.
#[test(tokio::test)]
async fn test_advance_records_scoped_cooldown_and_moves_to_next_profile() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", token_profile("sk-personal")),
        ("work", token_profile("sk-work")),
    ]);

    // Four hours ahead of `NOW`: inside the seven-day cap, so the reported
    // reset is recorded verbatim rather than being capped or defaulted.
    let reset = datetime!(2026-07-03 16:00:00 Z);
    let error = StreamError::subscription_exhausted(
        "spent",
        Some(reset),
        Some("seven_day_opus".to_owned()),
    );

    let next = advance(
        &config,
        Some(&store),
        &attempt_on(selected_profile("personal")),
        &error,
        MODEL,
        NOW(),
    )
    .await
    .expect("the chain has a second profile to fall to");

    assert_eq!(entry_of(&next), Some(profile("work")));
    assert_matches!(&next.route, Route::Http(Credential::Bearer(token)) if token == "sk-work");
    assert_eq!(switch_texts(&next), vec![
        "subscription (personal) limit reached, continuing with subscription (work)"
    ]);

    // The cooldown is persisted against the spent profile, at the scope and
    // expiry the provider reported.
    let spent = stored(&store, "personal");
    assert_eq!(spent.cooldowns.get("seven_day_opus"), Some(&reset));
    assert!(!spent.needs_relogin);

    // A resolution after the switch skips the spent profile on its own,
    // without being told which entry was spent.
    let after = resolve(&config, Some(&store), MODEL, NOW()).await.unwrap();
    assert_eq!(entry_of(&after), Some(profile("work")));
    assert_eq!(after.notices, vec![SkipNotice {
        entry: profile("personal"),
        condition: Condition::Cooldown,
        text: r#"subscription "personal" exhausted, resetting in 4 hours. Using "work" instead."#
            .to_owned(),
    }]);

    // The cooldown is scoped to the Opus family, so a Haiku request on the
    // same account still resolves the profile that was spent for Opus.
    let haiku = resolve(&config, Some(&store), "claude-haiku-4-5", NOW())
        .await
        .unwrap();
    assert_eq!(entry_of(&haiku), Some(profile("personal")));
}

/// A refused credential is marked for re-login rather than cooled down: no
/// allowance was spent, and waiting cannot help.
#[test(tokio::test)]
async fn test_advance_marks_refused_credential_for_relogin() {
    let config = anthropic_config(
        &["subscription:personal", "subscription:work"],
        UNSET_ENV_VAR,
    );
    let store = memory_store(&[
        ("personal", token_profile("sk-personal")),
        ("work", token_profile("sk-work")),
    ]);

    let next = advance(
        &config,
        Some(&store),
        &attempt_on(selected_profile("personal")),
        &StreamError::auth_rejected("OAuth token has been revoked"),
        MODEL,
        NOW(),
    )
    .await
    .expect("the chain has a second profile to fall to");

    assert_eq!(entry_of(&next), Some(profile("work")));
    assert_eq!(switch_texts(&next), vec![
        "subscription (personal) rejected, continuing with subscription (work)"
    ]);

    let spent = stored(&store, "personal");
    assert!(spent.needs_relogin);
    assert!(spent.cooldowns.is_empty());
}

/// The last entry in the chain has nothing to fall to, so the failure stays
/// terminal.
/// The cooldown is still recorded, so the next invocation starts from an
/// accurate picture instead of rediscovering the exhaustion.
#[test(tokio::test)]
async fn test_advance_past_the_last_entry_is_terminal_but_still_records() {
    let config = anthropic_config(&["subscription:personal"], UNSET_ENV_VAR);
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);

    let error = StreamError::subscription_exhausted("spent", None, None);
    assert!(
        advance(
            &config,
            Some(&store),
            &attempt_on(selected_profile("personal")),
            &error,
            MODEL,
            NOW()
        )
        .await
        .is_none()
    );

    let spent = stored(&store, "personal");
    assert!(
        spent.cooldowns.contains_key(SCOPE_ACCOUNT),
        "a rejection without a reported scope cools down the whole account"
    );
}

/// A skip restates a standing condition and is reported once per provider; a
/// switch is an event and is reported every time it happens.
#[test]
fn test_skip_notices_are_reported_once_and_switches_always() {
    let seen = SeenNotices::default();
    let attempt = || Attempt {
        notices: vec![SkipNotice {
            entry: AuthEntry::ApiKey(None),
            condition: Condition::KeyUnset,
            text: "skipping api_key: environment variable X is not set".to_owned(),
        }],
        switches: vec![Switch {
            text: "credential rejected (work) \u{2014} continuing with personal".to_owned(),
            exhausted: None,
        }],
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
