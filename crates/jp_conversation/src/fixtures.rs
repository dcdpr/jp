//! Fixtures for tests: this crate's own, and other crates' tests through the
//! `fixtures` feature.

use std::sync::Arc;

use chrono::{TimeZone as _, Utc};
use jp_config::AppConfig;

use crate::{ConversationStream, EventId};

impl EventId {
    /// Build a non-empty, readable ID for a test fixture.
    ///
    /// # Panics
    ///
    /// Panics if `value` is empty, which in a fixture is a mistake in the test
    /// rather than a condition to handle.
    #[doc(hidden)]
    #[must_use]
    pub fn fixed(value: &str) -> Self {
        Self::new(value).expect("event ID must not be empty")
    }
}

impl ConversationStream {
    /// An empty stream on [`AppConfig::new_test`], created at 2020-01-01
    /// 00:00:00 UTC.
    #[doc(hidden)]
    #[must_use]
    pub fn new_test() -> Self {
        Self::new(Arc::new(AppConfig::new_test()))
            .with_created_at(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap())
    }
}
