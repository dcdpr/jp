use chrono::TimeDelta;
use datetime_literal::datetime;

use super::*;

fn sub(name: &str) -> AuthEntry {
    AuthEntry::Subscription(Some(name.to_owned()))
}

fn cooling(until: DateTime<Utc>) -> Skip {
    Skip::cooldown(
        &sub("sub"),
        until,
        "subscription:sub cooling down".to_owned(),
    )
}

fn skip_notice(entry: AuthEntry, condition: Condition, text: &str) -> SkipNotice {
    SkipNotice {
        entry,
        condition,
        text: text.to_owned(),
    }
}

#[test]
fn a_cooldown_names_the_reset_and_the_credential_used_instead() {
    let now = datetime!(2026-12-10 10:00:00 Z);

    assert_eq!(
        cooling(datetime!(2026-12-12 00:00:00 Z))
            .into_notice(&sub("sub2"), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 2 days. Using "sub2" instead."#
    );
    assert_eq!(
        cooling(now + TimeDelta::minutes(190))
            .into_notice(&AuthEntry::ApiKey(None), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 3 hours. Using api key instead."#
    );
    assert_eq!(
        cooling(now + TimeDelta::seconds(30))
            .into_notice(&AuthEntry::ApiKey(Some("work".to_owned())), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 1 minute. Using api key "work" instead."#
    );
}

/// The reset duration is rounded to its largest unit and never formats as less
/// than one minute.
#[test]
fn a_reset_reads_in_its_largest_unit() {
    let now = datetime!(2026-12-10 10:00:00 Z);
    let reset = |delta| format_reset_duration(now + delta, now);

    assert_eq!(reset(TimeDelta::zero()), "1 minute");
    assert_eq!(reset(TimeDelta::seconds(61)), "2 minutes");
    assert_eq!(reset(TimeDelta::minutes(59)), "59 minutes");
    assert_eq!(reset(TimeDelta::minutes(60)), "1 hour");
    assert_eq!(reset(TimeDelta::minutes(89)), "1 hour");
    assert_eq!(reset(TimeDelta::minutes(90)), "2 hours");
    assert_eq!(reset(TimeDelta::minutes(23 * 60 + 40)), "1 day");
    assert_eq!(reset(TimeDelta::hours(35)), "1 day");
    assert_eq!(reset(TimeDelta::hours(36)), "2 days");
}

#[test]
fn any_other_skip_keeps_its_reason() {
    let skip = Skip::new(
        &AuthEntry::ApiKey(None),
        Condition::KeyUnset,
        "api_key: environment variable X is not set".to_owned(),
    );

    assert_eq!(
        skip.into_notice(&sub("sub"), datetime!(2026-12-10 10:00:00 Z)),
        skip_notice(
            AuthEntry::ApiKey(None),
            Condition::KeyUnset,
            "skipping api_key: environment variable X is not set"
        )
    );
}

#[test]
fn a_key_is_first_once() {
    let seen = SeenNotices::default();

    assert!(seen.first("skipping api_key: environment variable X is not set"));
    assert!(!seen.first("skipping api_key: environment variable X is not set"));
    assert!(seen.first("skipping api_key: environment variable Y is not set"));
}

/// A skip is keyed by its entry and condition: the same condition on the same
/// entry is reported once, while another condition or another entry is still
/// reported.
#[test]
fn a_skip_is_first_once_per_entry_and_condition() {
    let seen = SeenNotices::default();

    assert!(seen.first_skip(&sub("sub"), Condition::Cooldown));
    assert!(!seen.first_skip(&sub("sub"), Condition::Cooldown));
    assert!(seen.first_skip(&sub("sub"), Condition::Relogin));
    assert!(seen.first_skip(&sub("sub2"), Condition::Cooldown));
}

/// One provider serves multiple models, so a subscription skipped for an
/// unsupported model can later be skipped for needing re-login, and that second
/// skip carries the login command.
#[test]
fn a_new_condition_on_a_reported_entry_is_reported() {
    let seen = SeenNotices::default();
    let not_served = skip_notice(
        sub("personal"),
        Condition::ModelNotServed,
        "skipping subscription:personal does not serve gpt-4.1",
    );
    let relogin = skip_notice(
        sub("personal"),
        Condition::Relogin,
        "skipping subscription:personal needs re-login",
    );

    assert_eq!(seen.report(vec![not_served], vec![]), vec![
        "skipping subscription:personal does not serve gpt-4.1"
    ]);
    assert_eq!(seen.report(vec![relogin.clone()], vec![]), vec![
        "skipping subscription:personal needs re-login"
    ]);
    assert_eq!(seen.report(vec![relogin], vec![]), Vec::<String>::new());
}

/// A switch caused by an exhausted quota suppresses the subsequent cooldown
/// skip; a switch caused by a rejected credential does not suppress the
/// re-login skip, which includes the login command.
#[test]
fn a_switch_suppresses_only_the_cooldown_it_reported() {
    let seen = SeenNotices::default();
    let switches = vec![
        Switch {
            text: "subscription (sub) limit reached, continuing with subscription (sub2)"
                .to_owned(),
            exhausted: Some(sub("sub")),
        },
        Switch {
            text: "subscription (sub2) rejected, continuing with api key".to_owned(),
            exhausted: None,
        },
    ];

    assert_eq!(seen.report(vec![], switches), vec![
        "subscription (sub) limit reached, continuing with subscription (sub2)",
        "subscription (sub2) rejected, continuing with api key",
    ]);
    assert_eq!(
        seen.report(
            vec![
                skip_notice(sub("sub"), Condition::Cooldown, "sub cooling down"),
                skip_notice(sub("sub2"), Condition::Relogin, "sub2 needs re-login"),
            ],
            vec![]
        ),
        vec!["sub2 needs re-login"]
    );
}

/// A provider is cloned into every stream it opens, and a key one stream
/// records has to be seen by the next.
#[test]
fn clones_share_one_record() {
    let seen = SeenNotices::default();
    let clone = seen.clone();

    assert!(seen.first("seven_day@0.75"));
    assert!(!clone.first("seven_day@0.75"));
}
