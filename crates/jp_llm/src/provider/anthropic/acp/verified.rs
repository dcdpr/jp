//! Login checks remembered across the providers of one process.
//!
//! Checking a login spawns three processes and takes over half a second.
//! A query checks before its model lookup, before its request, and again for an
//! inquiry or a background task on another provider instance, all within
//! seconds of each other, so a success is remembered for [`VERIFIED_FOR`].

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use tokio::sync::Mutex as AsyncMutex;

/// How long a successful check stands before the login is checked again.
///
/// Short enough that a long-running host notices a login that lapsed.
pub(super) const VERIFIED_FOR: Duration = Duration::from_secs(300);

/// When one login last passed its check, held while the check runs.
type LastVerified = Arc<AsyncMutex<Option<Instant>>>;

/// When each login, keyed by its directory, last passed its check.
///
/// A failed check is never remembered, so fixing the installation or signing in
/// again takes effect on the next call.
#[derive(Debug)]
pub(super) struct VerifiedLogins {
    ttl: Duration,
    logins: Mutex<HashMap<Option<Utf8PathBuf>, LastVerified>>,
}

impl VerifiedLogins {
    pub(super) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            logins: Mutex::new(HashMap::new()),
        }
    }

    /// Run `check` for the login in `directory`, unless it passed within the
    /// TTL.
    ///
    /// Concurrent calls for one login wait for the check already running rather
    /// than starting their own.
    pub(super) async fn verify<F, Fut, E>(
        &self,
        directory: Option<Utf8PathBuf>,
        check: F,
    ) -> Result<(), E>
    where
        F: FnOnce(Option<Utf8PathBuf>) -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        let login = self
            .logins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(directory.clone())
            .or_default()
            .clone();

        let mut verified_at = login.lock().await;
        if verified_at.is_some_and(|at| at.elapsed() < self.ttl) {
            return Ok(());
        }

        check(directory).await?;
        *verified_at = Some(Instant::now());
        Ok(())
    }
}

#[cfg(test)]
#[path = "verified_tests.rs"]
mod tests;
