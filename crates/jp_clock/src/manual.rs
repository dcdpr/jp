//! Deterministic clock for tests.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use jiff::{Timestamp, ZonedDateTime};

use crate::Clock;

/// A clock holding a fixed time that tests can set and advance.
///
/// Defaults to the Unix epoch in UTC unless constructed with
/// [`ManualClock::new`].
/// Share it as an `Arc<ManualClock>`: pass it as `Arc<dyn Clock>` to the code
/// under test and keep the `Arc<ManualClock>` handle to advance or set the
/// time.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<ZonedDateTime>,
}

impl ManualClock {
    /// Construct a clock set to `now`, keeping `now`'s time zone.
    #[must_use]
    pub fn new(now: ZonedDateTime) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    /// Set the clock to `now`, keeping its time zone.
    pub fn set(&self, now: Timestamp) {
        let mut current = self.lock();
        *current = now.to_zoned_datetime(current.time_zone().clone());
    }

    /// Advance the clock by `by`, saturating at [`Timestamp::MAX`].
    pub fn advance(&self, by: Duration) {
        let mut current = self.lock();
        *current = current.saturating_add(by);
    }

    fn lock(&self) -> MutexGuard<'_, ZonedDateTime> {
        // The guarded value is replaced in a single assignment, so a panic
        // while holding the lock cannot leave it partially updated.
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new(ZonedDateTime::UNIX_EPOCH)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        self.lock().timestamp()
    }

    fn zoned_now(&self) -> ZonedDateTime {
        self.lock().clone()
    }
}
