//! Process-wide cache for ACP login verification checks.
//!
//! Verifying a login spawns three subprocesses and takes over 500 ms.
//! A single query checks before model lookup, before the chat request, and
//! again for inquiries or background tasks on separate provider instances, so
//! successful checks are cached for [`VERIFIED_FOR`], along with what they
//! returned.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use tokio::sync::Mutex as AsyncMutex;

/// TTL for a successful login verification check.
///
/// Short enough that a long-running process detects a lapsed login.
pub(super) const VERIFIED_FOR: Duration = Duration::from_secs(300);

/// When the last successful check for one login ran and what it returned,
/// guarded by a mutex while a check is in flight.
type LastVerified<T> = Arc<AsyncMutex<Option<(Instant, T)>>>;

/// Cache of recent login verification results, keyed by login directory.
///
/// Failed checks are not cached so fixing the installation or signing in takes
/// effect on the next call.
#[derive(Debug)]
pub(super) struct VerifiedLogins<T> {
    ttl: Duration,
    logins: Mutex<HashMap<Option<Utf8PathBuf>, LastVerified<T>>>,
}

impl<T: Clone> VerifiedLogins<T> {
    pub(super) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            logins: Mutex::new(HashMap::new()),
        }
    }

    /// Run `check` for `directory` unless a previous check succeeded within the
    /// TTL, and return what the check that succeeded returned.
    ///
    /// Concurrent callers for the same login wait for the in-flight check
    /// rather than running duplicate checks.
    pub(super) async fn verify<F, Fut, E>(
        &self,
        directory: Option<Utf8PathBuf>,
        check: F,
    ) -> Result<T, E>
    where
        F: FnOnce(Option<Utf8PathBuf>) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let login = self
            .logins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(directory.clone())
            .or_default()
            .clone();

        let mut verified = login.lock().await;
        if let Some((at, result)) = verified.as_ref()
            && at.elapsed() < self.ttl
        {
            return Ok(result.clone());
        }

        let result = check(directory).await?;
        *verified = Some((Instant::now(), result.clone()));
        Ok(result)
    }
}

#[cfg(test)]
#[path = "verified_tests.rs"]
mod tests;
