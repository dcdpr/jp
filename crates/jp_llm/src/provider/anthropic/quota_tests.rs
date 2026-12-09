use datetime_literal::datetime;
use test_log::test;

use super::*;
use crate::provider::anthropic::resolve::{
    resolve,
    tests::test_support::{
        MODEL, NOW, SET_ENV_VAR, anthropic_config, entry_of, memory_store, selected_profile,
        stored, token_profile,
    },
};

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
#[test(tokio::test)]
async fn test_spent_window_on_a_successful_response_records_a_cooldown() {
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);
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
    let after = resolve(&config, Some(&store), MODEL, NOW()).await.unwrap();
    assert_eq!(entry_of(&after), Some(AuthEntry::ApiKey(None)));
}

/// An `api_key` request has no stored profile, so there is nothing to record
/// against; the notice still tells the user what happened.
#[test]
fn test_spent_window_without_a_profile_records_nothing() {
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);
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
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);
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

/// A response with no quota headers at all (an API key account, or a provider
/// that stopped sending them) says nothing and changes nothing.
#[test]
fn test_response_without_quota_headers_is_silent() {
    let store = memory_store(&[("personal", token_profile("sk-personal"))]);
    let watch = QuotaWatch::new(Some(&store), Some(&selected_profile("personal")));

    assert_eq!(watch.observe(&UnifiedRateLimit::default(), NOW()), []
        as [String; 0]);
    assert!(stored(&store, "personal").cooldowns.is_empty());
}
