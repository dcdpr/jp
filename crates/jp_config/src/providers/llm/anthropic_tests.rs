use schematic::PartialConfig as _;
use serde_json::{json, to_value};
use test_log::test;

use super::*;
use crate::{AppConfig, assignment::KvAssignment, util::build};

#[test]
fn acp_config_dirs_assignment_round_trip() {
    let mut partial = PartialAnthropicConfig::default();
    partial
        .assign_strict(
            r#"acp_config_dirs:={"sub":"/accounts/sub","sub2":"/accounts/sub2"}"#
                .parse()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        to_value(&partial).unwrap()["acp_config_dirs"],
        json!({"sub": "/accounts/sub", "sub2": "/accounts/sub2"})
    );
    partial
        .assign_strict("acp_config_dirs.sub=/accounts/first".parse().unwrap())
        .unwrap();
    partial
        .assign_strict("acp_config_dirs.sub2:=null".parse().unwrap())
        .unwrap();
    assert_eq!(
        to_value(&partial).unwrap()["acp_config_dirs"],
        json!({"sub": "/accounts/first"})
    );
    partial
        .assign_strict("acp_config_dirs:=null".parse().unwrap())
        .unwrap();
    assert_eq!(to_value(&partial).unwrap().get("acp_config_dirs"), None);
}

#[test]
fn acp_config_dirs_layering_and_delta() {
    let mut before = PartialAnthropicConfig::default();
    before
        .assign_strict(
            r#"acp_config_dirs:={"sub":"/accounts/sub","sub2":"/accounts/sub2"}"#
                .parse()
                .unwrap(),
        )
        .unwrap();
    let mut after = PartialAnthropicConfig::default();
    after
        .assign_strict(r#"acp_config_dirs:={"sub2":"/accounts/second"}"#.parse().unwrap())
        .unwrap();
    let mut layered = before.clone();
    layered.merge(&(), after.clone()).unwrap();
    assert_eq!(layered, after);
    let delta = before.delta(after.clone());
    before.merge(&(), delta).unwrap();
    assert_eq!(before, after);
    assert_eq!(before.delta(after.clone()).acp_config_dirs, None);
    assert_eq!(
        PartialAnthropicConfig::default().fill_from(after.clone()),
        after
    );
    let empty = PartialAnthropicConfig {
        acp_config_dirs: Some(BTreeMap::new()),
        ..Default::default()
    };
    assert_eq!(empty.clone().fill_from(after), empty);
}

#[test]
fn acp_config_dirs_resolved_round_trip() {
    // Building the root also requires a model, supplied by the test config.
    let mut partial = AppConfig::new_test().to_partial();
    partial
        .assign_strict(
            r#"providers.llm.anthropic.acp_config_dirs:={"sub":"/accounts/sub"}"#
                .parse()
                .unwrap(),
        )
        .unwrap();
    let config = build(partial).unwrap();
    assert_eq!(
        config.providers.llm.anthropic.acp_config_dirs,
        BTreeMap::from([("sub".into(), "/accounts/sub".into())])
    );
    let rebuilt = build(config.to_partial()).unwrap();
    assert_eq!(
        rebuilt.providers.llm.anthropic.acp_config_dirs,
        config.providers.llm.anthropic.acp_config_dirs
    );
}

#[test]
fn subscription_flow_defaults_to_acp_without_changing_auth() {
    let config = AppConfig::new_test().providers.llm.anthropic;
    assert_eq!(config.subscription_flow, SubscriptionFlow::Acp);
    assert_eq!(config.auth, vec![AuthEntry::ApiKey(None)]);
}

#[test]
fn subscription_flow_assign_merge_and_delta() {
    let mut before = PartialAnthropicConfig::default();
    before
        .assign_strict("subscription_flow=direct".parse().unwrap())
        .unwrap();
    assert_eq!(before.subscription_flow, Some(SubscriptionFlow::Direct));
    let mut after = before.clone();
    after
        .assign_strict("subscription_flow=acp".parse().unwrap())
        .unwrap();
    let delta = before.delta(after.clone());
    before.merge(&(), delta).unwrap();
    assert_eq!(before, after);
    assert_eq!(before.delta(after).subscription_flow, None);
}

#[test]
fn subscription_flow_defaults_fill_and_round_trip() {
    let mut config = AppConfig::new_test().providers.llm.anthropic;
    config.subscription_flow = SubscriptionFlow::Direct;
    let partial = config.to_partial();
    assert_eq!(partial.subscription_flow, Some(SubscriptionFlow::Direct));
    let filled = PartialAnthropicConfig::default().fill_from(partial.clone());
    assert_eq!(filled.subscription_flow, Some(SubscriptionFlow::Direct));
    let mut explicit = PartialAnthropicConfig::default();
    explicit
        .assign_strict("subscription_flow=acp".parse().unwrap())
        .unwrap();
    assert_eq!(
        explicit.fill_from(partial).subscription_flow,
        Some(SubscriptionFlow::Acp)
    );
}

#[test]
fn subscription_flow_null_clears_the_partial() {
    let mut config = PartialAnthropicConfig::default();
    config
        .assign_strict("subscription_flow=direct".parse().unwrap())
        .unwrap();
    config
        .assign_strict("subscription_flow:=null".parse().unwrap())
        .unwrap();
    assert_eq!(config.subscription_flow, None);
}

#[test]
fn subscription_flow_serde_and_validation() {
    assert_eq!(
        serde_json::to_string(&SubscriptionFlow::Direct).unwrap(),
        r#""direct""#
    );
    assert_eq!(
        serde_json::from_str::<SubscriptionFlow>(r#""acp""#).unwrap(),
        SubscriptionFlow::Acp
    );
    assert!(serde_json::from_str::<SubscriptionFlow>(r#""automatic""#).is_err());
    let mut config = PartialAnthropicConfig::default();
    assert!(
        config
            .assign_strict("subscription_flow=automatic".parse().unwrap())
            .is_err()
    );
}

#[test]
fn test_auth_entry_from_str() {
    let cases = [
        ("api_key", Ok(AuthEntry::ApiKey(None))),
        ("subscription", Ok(AuthEntry::Subscription(None))),
        // Each kind has a shorthand, meaning exactly the long form.
        ("api", Ok(AuthEntry::ApiKey(None))),
        ("sub", Ok(AuthEntry::Subscription(None))),
        (
            "subscription:personal",
            Ok(AuthEntry::Subscription(Some("personal".to_owned()))),
        ),
        (
            "sub:personal",
            Ok(AuthEntry::Subscription(Some("personal".to_owned()))),
        ),
        (
            "api_key:work",
            Ok(AuthEntry::ApiKey(Some("work".to_owned()))),
        ),
        ("api:work", Ok(AuthEntry::ApiKey(Some("work".to_owned())))),
        // Names are case-sensitive and preserved verbatim.
        (
            "subscription:Work",
            Ok(AuthEntry::Subscription(Some("Work".to_owned()))),
        ),
        // A trailing colon names nothing, which is a typo rather than a bare
        // kind.
        ("subscription:", Err(())),
        ("api_key:", Err(())),
        // A bare word is a credential name, whatever it says. Resolution is
        // where an unknown one is caught, and it reports what is configured.
        ("API_KEY", Ok(AuthEntry::Named("API_KEY".to_owned()))),
        ("token", Ok(AuthEntry::Named("token".to_owned()))),
        // The spelling the chain first shipped with, which stored
        // conversations still carry.
        ("profile", Ok(AuthEntry::Subscription(None))),
        (
            "profile:work",
            Ok(AuthEntry::Subscription(Some("work".to_owned()))),
        ),
        ("profile:", Err(())),
        ("", Err(())),
    ];

    for (input, expected) in cases {
        let actual = input.parse::<AuthEntry>();
        match expected {
            Ok(entry) => assert_eq!(actual.unwrap(), entry, "input: {input:?}"),
            Err(()) => assert!(actual.is_err(), "input: {input:?}"),
        }
    }
}

#[test]
fn test_auth_entry_display_roundtrip() {
    let entries = [
        AuthEntry::ApiKey(None),
        AuthEntry::ApiKey(Some("work".to_owned())),
        AuthEntry::Subscription(None),
        AuthEntry::Subscription(Some("personal".to_owned())),
    ];

    for entry in entries {
        let rendered = entry.to_string();
        assert_eq!(rendered.parse::<AuthEntry>().unwrap(), entry);
    }
}

/// A bare name may turn out to be a subscription, so a chain containing one has
/// to open the credential store to find out.
///
/// A provider deciding this by matching `Subscription` alone leaves every bare
/// name unresolvable, which is what a caller sees as `no credential named
/// 'personal'` while that credential sits in the store.
#[test]
fn test_a_bare_name_may_need_the_credential_store() {
    assert!(AuthEntry::Named("personal".to_owned()).may_need_store());
    assert!(AuthEntry::Subscription(None).may_need_store());
    assert!(AuthEntry::Subscription(Some("personal".to_owned())).may_need_store());

    // An API key is read from the environment, so the store is never involved.
    assert!(!AuthEntry::ApiKey(None).may_need_store());
    assert!(!AuthEntry::ApiKey(Some("work".to_owned())).may_need_store());
}

/// A shorthand is a way to type an entry, not a second way to store one.
#[test]
fn test_auth_entry_shorthands_are_written_back_in_full() {
    for (shorthand, canonical) in [
        ("api", "api_key"),
        ("api:work", "api_key:work"),
        ("sub", "subscription"),
        ("sub:personal", "subscription:personal"),
        ("profile", "subscription"),
        ("profile:personal", "subscription:personal"),
    ] {
        let entry: AuthEntry = shorthand.parse().unwrap();
        assert_eq!(entry.to_string(), canonical);
    }
}

#[test]
fn test_auth_entry_serde() {
    let entry: AuthEntry = serde_json::from_str(r#""subscription:work""#).unwrap();
    assert_eq!(entry, AuthEntry::Subscription(Some("work".to_owned())));
    assert_eq!(
        serde_json::to_string(&entry).unwrap(),
        r#""subscription:work""#
    );

    let error = serde_json::from_str::<AuthEntry>(r#""bogus:x""#).unwrap_err();
    assert!(error.to_string().contains("unrecognized auth chain entry"));
}

#[test]
fn test_default_auth_chain_is_api_key() {
    let config = AppConfig::new_test();
    assert_eq!(config.providers.llm.anthropic.auth, vec![
        AuthEntry::ApiKey(None)
    ]);
}

#[test]
fn test_validate_rejects_empty_auth_chain() {
    let mut config = AppConfig::new_test();
    config.providers.llm.anthropic.auth = vec![];

    let error = config.providers.llm.anthropic.validate().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("must contain at least one entry")
    );
}

#[test]
fn test_validate_rejects_duplicate_auth_entries() {
    let mut config = AppConfig::new_test();
    config.providers.llm.anthropic.auth = vec![
        AuthEntry::Subscription(Some("work".to_owned())),
        AuthEntry::ApiKey(None),
        AuthEntry::Subscription(Some("work".to_owned())),
    ];

    let error = config.providers.llm.anthropic.validate().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("duplicate entry subscription:work")
    );
}

#[test]
fn test_assign_auth_chain() {
    let mut partial = PartialAnthropicConfig::default();
    let kv: KvAssignment = r#"auth:=["subscription:personal","api_key"]"#.parse().unwrap();
    partial.assign_strict(kv).unwrap();

    assert_eq!(
        partial.auth,
        Some(vec![
            AuthEntry::Subscription(Some("personal".to_owned())),
            AuthEntry::ApiKey(None),
        ])
    );
}

#[test]
fn test_assign_auth_chain_from_comma_separated_string() {
    // The string form used by `JP_CFG_PROVIDERS_LLM_ANTHROPIC_AUTH` and
    // plain `--cfg key=value` assignments.
    let mut partial = PartialAnthropicConfig::default();
    let kv: KvAssignment = "auth=subscription:personal,api_key".parse().unwrap();
    partial.assign_strict(kv).unwrap();

    assert_eq!(
        partial.auth,
        Some(vec![
            AuthEntry::Subscription(Some("personal".to_owned())),
            AuthEntry::ApiKey(None),
        ])
    );
}

#[test]
fn test_assign_auth_chain_null_clears_to_none() {
    let mut partial = partial_with_auth(&[AuthEntry::ApiKey(None)]);

    let kv: KvAssignment = "auth:=null".parse().unwrap();
    partial.assign_strict(kv).unwrap();

    // `None` and `Some([])` merge differently: `None` lets a later layer's
    // chain land verbatim, `Some([])` replaces it with an empty chain that
    // validation rejects.
    assert_eq!(partial.auth, None);
}

fn partial_with_auth(chain: &[AuthEntry]) -> PartialAnthropicConfig {
    PartialAnthropicConfig {
        auth: Some(chain.to_vec()),
        ..PartialAnthropicConfig::default()
    }
}

/// Assert that folding the delta between two chains onto `before` yields
/// `after`.
///
/// Order is part of the assertion: the chain is a fallback order, so a delta
/// that reproduces the entries but not their sequence silently changes which
/// credential pays for the request.
fn assert_auth_delta_law(before: &[AuthEntry], after: &[AuthEntry]) {
    let prev = partial_with_auth(before);
    let next = partial_with_auth(after);

    let delta = prev.delta(next.clone());

    let mut folded = prev;
    folded
        .merge(&(), delta)
        .expect("folding a delta cannot fail");

    assert_eq!(
        folded.auth, next.auth,
        "{before:?} -> {after:?} did not fold back to the new chain"
    );
}

#[test]
fn test_auth_delta_law_holds_for_a_removed_entry() {
    assert_auth_delta_law(
        &[
            AuthEntry::Subscription(Some("work".to_owned())),
            AuthEntry::ApiKey(None),
        ],
        &[AuthEntry::Subscription(Some("work".to_owned()))],
    );
}

#[test]
fn test_auth_delta_law_holds_for_a_reordered_chain() {
    assert_auth_delta_law(
        &[
            AuthEntry::Subscription(Some("work".to_owned())),
            AuthEntry::ApiKey(None),
        ],
        &[
            AuthEntry::ApiKey(None),
            AuthEntry::Subscription(Some("work".to_owned())),
        ],
    );
}

#[test]
fn test_auth_delta_law_holds_for_an_added_entry() {
    assert_auth_delta_law(&[AuthEntry::Subscription(Some("work".to_owned()))], &[
        AuthEntry::Subscription(Some("work".to_owned())),
        AuthEntry::ApiKey(None),
    ]);
}

#[test]
fn test_auth_delta_is_empty_for_an_unchanged_chain() {
    let prev = partial_with_auth(&[AuthEntry::ApiKey(None)]);

    let delta = prev.delta(partial_with_auth(&[AuthEntry::ApiKey(None)]));

    assert_eq!(delta.auth, None);
}

#[test]
fn test_assign_auth_chain_rejects_unrecognized_kind() {
    let mut partial = PartialAnthropicConfig::default();
    let kv: KvAssignment = r#"auth:=["bogus:x"]"#.parse().unwrap();

    assert!(partial.assign_strict(kv).is_err());
}

/// A bare word is a name, so the chain accepts it and resolution decides.
/// Rejecting it here would need the credential store, which config never sees.
#[test]
fn test_assign_auth_chain_accepts_a_bare_name() {
    let mut partial = PartialAnthropicConfig::default();
    let kv: KvAssignment = r#"auth:=["personal"]"#.parse().unwrap();

    partial.assign_strict(kv).unwrap();
    assert_eq!(
        partial.auth,
        Some(vec![AuthEntry::Named("personal".to_owned())])
    );
}

#[test]
fn test_assign_beta_headers() {
    let mut partial = PartialAnthropicConfig::default();
    let kv: KvAssignment = r#"beta_headers:=["context-editing-2025-06-27"]"#.parse().unwrap();
    partial.assign_strict(kv).unwrap();

    assert_eq!(
        partial.beta_headers,
        Some(vec!["context-editing-2025-06-27".to_owned()].into())
    );
}
