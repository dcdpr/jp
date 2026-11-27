//! Reading the current time through a seam.
//!
//! [`Clock`] is how code that stamps or compares times asks what time it is.
//! [`SystemClock`] reads the operating system's clock and time zone; with the
//! `mock` feature, `ManualClock` holds a time that tests set and advance, so
//! that code is tested without depending on when, or where, it runs.
//!
//! A caller holds an `Arc<dyn Clock>` and is handed the clock by whoever
//! constructs it, rather than reading the time itself.

use std::fmt;

use jiff::{Timestamp, ZonedDateTime};

#[cfg(any(test, feature = "mock"))]
mod manual;

#[cfg(any(test, feature = "mock"))]
pub use manual::ManualClock;

/// A source of the current time.
pub trait Clock: Send + Sync + fmt::Debug {
    /// The current instant.
    fn now(&self) -> Timestamp;

    /// The current instant in the user's time zone.
    ///
    /// Use this, rather than [`Clock::now`], wherever the answer depends on the
    /// calendar: today's date, or a time shown to the user.
    fn zoned_now(&self) -> ZonedDateTime;
}

/// The operating system's clock, in the system's time zone.
///
/// The time zone follows `TZ` when it is set, and the platform's own setting
/// otherwise.
/// When neither can be read, the zone behaves as UTC.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn zoned_now(&self) -> ZonedDateTime {
        ZonedDateTime::now()
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
