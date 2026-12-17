//! Subscription quota state read from successful responses.
//!
//! [`QuotaWatch`] reads the unified quota headers on each response, surfaces
//! warning thresholds as notices, and records a spent window as a cooldown on
//! the stored profile so the next resolution skips that profile.
//! Rejected requests record their outcomes through [`resolve::advance`].
//!
//! [`resolve::advance`]: super::resolve::advance

use async_anthropic::errors::{UnifiedRateLimit, WindowUtilization};
use chrono::{DateTime, Utc};
use jp_config::providers::llm::anthropic::AuthEntry;
use jp_credentials::{
    CATEGORY_LLM, CredentialStore, PROVIDER_ANTHROPIC, SCOPE_ACCOUNT, cooldown_until,
};
use tracing::debug;

use super::resolve::{Selected, report_write};
use crate::provider::notices::SeenNotices;

/// Tracks subscription quota state from response headers.
///
/// The unified quota headers appear on every response, not only on rejections,
/// so a spent allowance is visible without waiting for a request to fail.
/// An account with paid extra usage enabled keeps serving requests past its
/// window and bills them, so reading successful responses is the only way JP
/// learns the allowance is spent.
#[derive(Debug, Clone, Default)]
pub(super) struct QuotaWatch {
    /// Credential store for persisting cooldowns.
    ///
    /// `None` when the request has no stored profile (such as an `api_key`).
    store: Option<CredentialStore>,

    /// Stored profile name and its generation at resolution time.
    profile: Option<(String, u64)>,

    /// Warnings already surfaced, so a threshold crossed once is not reported
    /// on every later response.
    seen: SeenNotices,
}

impl QuotaWatch {
    /// Create a watcher for the stored subscription profile in `selected`, if
    /// any.
    pub(super) fn new(store: Option<&CredentialStore>, selected: Option<&Selected>) -> Self {
        let profile = selected.and_then(|selected| match (&selected.entry, selected.generation) {
            (AuthEntry::Subscription(Some(name)), Some(generation)) => {
                Some((name.clone(), generation))
            }
            _ => None,
        });

        Self {
            store: profile.is_some().then(|| store.cloned()).flatten(),
            profile,
            seen: SeenNotices::default(),
        }
    }

    /// Share `seen` with the rest of the provider, so a warning surfaced by one
    /// request is not repeated by the next.
    #[must_use]
    pub(super) fn with_seen(mut self, seen: SeenNotices) -> Self {
        self.seen = seen;
        self
    }

    /// Process quota headers from a successful response.
    ///
    /// Returns user-facing notices to display.
    /// Records a spent allowance as a cooldown so the next resolution skips
    /// this profile instead of billing another request against paid extra
    /// usage.
    pub(super) fn observe(&self, limits: &UnifiedRateLimit, now: DateTime<Utc>) -> Vec<String> {
        if limits.is_empty() {
            return vec![];
        }

        // The window is spent even though the request went through, which
        // means paid extra usage served it.
        if limits.is_rejected() {
            let scope = limits
                .representative_claim
                .as_deref()
                .unwrap_or(SCOPE_ACCOUNT);

            self.record(scope, limits.reset.and_then(reset_at), now);

            return vec![format!(
                "{} spent; this request was billed as extra usage",
                window_name(scope)
            )];
        }

        // Keyed on the window and threshold rather than the text, which
        // changes with every percentage point the window fills.
        limits
            .warning()
            .filter(|window| {
                self.seen.first(&format!(
                    "{}@{:?}",
                    window.claim, window.surpassed_threshold
                ))
            })
            .map_or_default(|window| vec![warning_notice(window)])
    }

    /// Record a cooldown against the watched profile, best-effort.
    fn record(&self, scope: &str, reset: Option<DateTime<Utc>>, now: DateTime<Utc>) {
        let (Some(store), Some((profile, generation))) = (&self.store, &self.profile) else {
            return;
        };

        let until = cooldown_until(reset, now);
        debug!(
            profile,
            scope,
            %until,
            "Recording quota cooldown reported by a successful response."
        );

        report_write(
            profile,
            store.record_cooldown(
                CATEGORY_LLM,
                PROVIDER_ANTHROPIC,
                profile,
                *generation,
                scope,
                until,
            ),
        );
    }
}

/// Convert a Unix timestamp in seconds to a UTC [`DateTime`].
pub(super) fn reset_at(seconds: u64) -> Option<DateTime<Utc>> {
    i64::try_from(seconds)
        .ok()
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
}

/// Map a quota claim to its user-facing window name.
///
/// Matches the terminology in Anthropic's subscription UI.
fn window_name(claim: &str) -> &str {
    match claim {
        "five_hour" => "session limit",
        "seven_day" => "weekly limit",
        "seven_day_opus" => "Opus weekly limit",
        "seven_day_sonnet" => "Sonnet weekly limit",
        "overage" => "extra usage limit",
        other => other,
    }
}

/// Format a notice for a window that has crossed a warning threshold.
fn warning_notice(window: &WindowUtilization) -> String {
    let name = window_name(&window.claim);

    let used = window.utilization.map_or_else(
        || "nearly spent".to_owned(),
        |fraction| format!("{:.0}% used", fraction * 100.0),
    );

    match window.reset.and_then(reset_at) {
        Some(reset) => format!(
            "{name} {used}, resets {}",
            reset.format("%Y-%m-%d %H:%M UTC")
        ),
        None => format!("{name} {used}"),
    }
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod tests;
