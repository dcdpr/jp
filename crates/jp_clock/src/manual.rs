//! A clock that only moves when it is told to.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use jiff::{Timestamp, ZonedDateTime};

use crate::Clock;

/// A clock holding a fixed time that its owner sets and advances.
///
/// It starts at the Unix epoch in UTC unless built with [`ManualClock::new`].
/// Share it as an `Arc<ManualClock>`: the code under test reads it through an
/// `Arc<dyn Clock>`, and the test keeps a handle to move it.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<ZonedDateTime>,
}

impl ManualClock {
    /// A clock reading `now`, in `now`'s time zone.
    #[must_use]
    pub fn new(now: ZonedDateTime) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    /// Move the clock to `now`, keeping its time zone.
    pub fn set(&self, now: Timestamp) {
        let mut current = self.lock();
        *current = now.to_zoned_datetime(current.time_zone().clone());
    }

    /// Move the clock forward by `by`.
    ///
    /// Stops at the latest time jiff represents, at the end of the year 9999.
    pub fn advance(&self, by: Duration) {
        let mut current = self.lock();
        *current = current.saturating_add(by);
    }

    fn lock(&self) -> MutexGuard<'_, ZonedDateTime> {
        // The guarded value is replaced whole, never half-written, so a panic
        // while it was held leaves nothing inconsistent behind.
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
