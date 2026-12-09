use std::{sync::Arc, time::Duration};

use jiff::{
    Timestamp, ZonedDateTime,
    civil::date,
    tz::{self, TimeZone},
};

use super::*;

#[test]
fn a_manual_clock_starts_at_the_unix_epoch_in_utc() {
    let clock = ManualClock::default();

    assert_eq!(clock.now(), Timestamp::UNIX_EPOCH);
    assert_eq!(
        clock.zoned_now().to_string(),
        "1970-01-01T00:00:00+00:00[UTC]"
    );
}

#[test]
fn advancing_a_manual_clock_moves_both_readings() {
    let clock = ManualClock::default();

    clock.advance(Duration::from_secs(90));

    assert_eq!(clock.now().to_string(), "1970-01-01T00:01:30Z");
    assert_eq!(
        clock.zoned_now().to_string(),
        "1970-01-01T00:01:30+00:00[UTC]"
    );
}

/// The zone decides the calendar date, so moving the clock must not reset it to
/// UTC: 23:30 UTC is already the next day two hours east.
#[test]
fn setting_a_manual_clock_keeps_its_time_zone() {
    let east = TimeZone::fixed(tz::offset(2));
    let clock = ManualClock::new(ZonedDateTime::new(Timestamp::UNIX_EPOCH, east));

    clock.set("2026-11-26T23:30:00Z".parse().unwrap());

    assert_eq!(clock.now().to_string(), "2026-11-26T23:30:00Z");
    assert_eq!(clock.zoned_now().date(), date(2026, 11, 27));
    assert_eq!(
        clock.zoned_now().to_string(),
        "2026-11-27T01:30:00+02:00[+02:00]"
    );
}

/// Code under test holds the clock as `Arc<dyn Clock>` while the test keeps its
/// own handle; a move through one is seen through the other.
#[test]
fn a_shared_manual_clock_moves_for_every_holder() {
    let clock = Arc::new(ManualClock::default());
    let held: Arc<dyn Clock> = clock.clone();

    clock.advance(Duration::from_secs(1));

    assert_eq!(held.now().to_string(), "1970-01-01T00:00:01Z");
}

#[test]
fn the_system_clock_reads_the_current_time() {
    let before = Timestamp::now();
    let read = SystemClock.now();
    let after = Timestamp::now();

    assert!(
        before <= read && read <= after,
        "{before} <= {read} <= {after}"
    );
}
