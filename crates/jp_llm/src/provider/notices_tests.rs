use chrono::TimeDelta;
use datetime_literal::datetime;

use super::*;

fn sub(name: &str) -> AuthEntry {
    AuthEntry::Subscription(Some(name.to_owned()))
}

fn cooling(until: DateTime<Utc>) -> Skip {
    Skip {
        entry: sub("sub"),
        reason: "subscription:sub cooling down".to_owned(),
        cooldown_until: Some(until),
    }
}

#[test]
fn a_cooldown_names_the_reset_and_the_credential_used_instead() {
    let now = datetime!(2026-12-10 10:00:00 Z);

    assert_eq!(
        cooling(datetime!(2026-12-12 00:00:00 Z))
            .notice(&sub("sub2"), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 2 days. Using "sub2" instead."#
    );
    assert_eq!(
        cooling(now + TimeDelta::minutes(190))
            .notice(&AuthEntry::ApiKey(None), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 3 hours. Using api key instead."#
    );
    assert_eq!(
        cooling(now + TimeDelta::seconds(30))
            .notice(&AuthEntry::ApiKey(Some("work".to_owned())), now)
            .text,
        r#"subscription "sub" exhausted, resetting in 1 minute. Using api key "work" instead."#
    );
}

/// The reset is rounded to its largest unit, and never reads as sooner than a
/// minute away.
#[test]
fn a_reset_reads_in_its_largest_unit() {
    let now = datetime!(2026-12-10 10:00:00 Z);
    let reset = |delta| reset_text(now + delta, now);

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
    let skip = Skip {
        entry: AuthEntry::ApiKey(None),
        reason: "api_key: environment variable X is not set".to_owned(),
        cooldown_until: None,
    };

    assert_eq!(
        skip.notice(&sub("sub"), datetime!(2026-12-10 10:00:00 Z)),
        SkipNotice {
            entry: AuthEntry::ApiKey(None),
            text: "skipping api_key: environment variable X is not set".to_owned(),
        }
    );
}

#[test]
fn a_key_is_first_once() {
    let seen = SeenNotices::default();

    assert!(seen.first("skipping api_key: environment variable X is not set"));
    assert!(!seen.first("skipping api_key: environment variable X is not set"));
    assert!(seen.first("skipping api_key: environment variable Y is not set"));
}

/// A skip is keyed by its entry, so a second reason for skipping the same entry
/// is not reported again, while another entry is.
#[test]
fn a_skip_is_first_once_per_entry() {
    let seen = SeenNotices::default();
    let sub = AuthEntry::Subscription(Some("sub".to_owned()));

    assert!(seen.first_skip(&sub));
    assert!(!seen.first_skip(&sub));
    assert!(seen.first_skip(&AuthEntry::Subscription(Some("sub2".to_owned()))));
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
