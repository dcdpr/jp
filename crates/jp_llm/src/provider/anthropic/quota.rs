//! Subscription quota state read from successful responses.
//!
//! [`QuotaWatch`] reads the unified quota headers each response carries,
//! surfaces warning thresholds as notices, and records a spent window as a
//! cooldown on the stored profile, so the next resolution moves off it.
//! A rejected request records its outcome through [`resolve::advance`].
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

/// Reads the subscription state a response reported.
///
/// The unified quota headers ride on every response, not only on a rejection,
/// so a spent allowance is visible without waiting for a request to fail.
/// That matters because an account with paid extra usage enabled keeps serving
/// requests past its window and bills them: without reading a successful
/// response, JP would never learn the allowance was gone.
#[derive(Debug, Clone, Default)]
pub(super) struct QuotaWatch {
    /// Where to record what a response reported.
    ///
    /// `None` for a request with no stored profile behind it (`api_key`), which
    /// has nothing to record against.
    store: Option<CredentialStore>,

    /// The stored profile the request authenticated as, and the generation it
    /// resolved at.
    profile: Option<(String, u64)>,

    /// Warnings already surfaced, so a threshold crossed once is not reported
    /// on every later response.
    seen: SeenNotices,
}

impl QuotaWatch {
    /// A watch over the profile `selected` names, if it names one.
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

    /// Act on what a response's quota headers reported.
    ///
    /// Returns the notices to surface as chrome.
    /// A spent allowance is recorded as a cooldown, so the next resolution
    /// moves off this profile instead of billing another request against paid
    /// extra usage.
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

/// Convert a reset reported as Unix seconds into a timestamp.
pub(super) fn reset_at(seconds: u64) -> Option<DateTime<Utc>> {
    i64::try_from(seconds)
        .ok()
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
}

/// How a usage window is named in user-facing output.
///
/// Matches the vocabulary Anthropic's own subscription UI uses, so the notice
/// names the same limit the user sees on their account.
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

/// The notice for a window that has crossed a warning threshold.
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
