//! Deduplication of provider notices across requests.
//!
//! A provider re-evaluates certain conditions on every request it sends, such
//! as a skipped credential, an exceeded quota threshold, or replayed reasoning
//! items that the API drops.
//! [`SeenNotices`] tracks which of these standing conditions have already been
//! reported so each is emitted at most once per provider instance.
//!
//! Event notices (such as a credential switch or a request billed as extra
//! usage) are emitted every time they occur and are not recorded in
//! [`SeenNotices`].

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
};

use chrono::{DateTime, Utc};
use jp_config::providers::llm::AuthEntry;

use crate::error::StreamError;

/// Why a credential chain entry cannot serve a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Condition {
    /// The credential's quota or rate limit is exhausted until a recorded reset
    /// time.
    Cooldown,

    /// The provider rejected the credential, so it requires a fresh login.
    Relogin,

    /// The credential cannot serve the requested model.
    ModelNotServed,

    /// The environment variable holding the API key is not set.
    KeyUnset,
}

/// A credential chain entry skipped during resolution, before the final
/// credential is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skip {
    /// The skipped entry, with any bare `subscription` resolved to its profile
    /// name.
    pub entry: AuthEntry,

    pub condition: Condition,

    /// Why the entry was skipped, included in the error when the entire chain
    /// is exhausted.
    pub reason: String,

    /// Cooldown expiration time for [`Condition::Cooldown`].
    pub cooldown_until: Option<DateTime<Utc>>,
}

impl Skip {
    /// Create a skip for any condition other than a cooldown.
    pub(crate) fn new(entry: &AuthEntry, condition: Condition, reason: String) -> Self {
        Self {
            entry: entry.clone(),
            condition,
            reason,
            cooldown_until: None,
        }
    }

    /// Create a cooldown skip for an entry exhausted until `until`.
    pub(crate) fn cooldown(entry: &AuthEntry, until: DateTime<Utc>, reason: String) -> Self {
        Self {
            cooldown_until: Some(until),
            ..Self::new(entry, Condition::Cooldown, reason)
        }
    }

    /// Build a [`SkipNotice`] for this skip once `selected` has been chosen.
    ///
    /// Cooldown notices name the reset time and the replacement credential; all
    /// other skips report their `reason`.
    pub(crate) fn into_notice(self, selected: &AuthEntry, now: DateTime<Utc>) -> SkipNotice {
        let text = match self.cooldown_until {
            Some(until) => format!(
                "{} exhausted, resetting in {}. Using {} instead.",
                format_entry(&self.entry),
                format_reset_duration(until, now),
                format_replacement(&self.entry, selected),
            ),
            None => format!("skipping {}", self.reason),
        };

        SkipNotice {
            entry: self.entry,
            condition: self.condition,
            text,
        }
    }
}

/// A notice that resolution skipped a credential chain entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkipNotice {
    pub entry: AuthEntry,
    pub condition: Condition,
    pub text: String,
}

/// A notice that a failed request moved onto another credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Switch {
    pub text: String,

    /// The entry the request switched away from because its quota was
    /// exhausted.
    ///
    /// A subsequent cooldown skip for this entry restates the switch and is
    /// suppressed.
    /// For a rejected credential this is `None`, because the subsequent
    /// re-login skip includes the login command that the switch notice omits.
    pub exhausted: Option<AuthEntry>,
}

impl Switch {
    /// Create a switch notice for moving off `from` after `error`.
    pub(crate) fn new(text: String, from: &AuthEntry, error: &StreamError) -> Self {
        Self {
            text,
            exhausted: (!error.is_auth_rejected()).then(|| from.clone()),
        }
    }
}

/// Format an entry as its kind, followed by its quoted name when present.
fn format_entry(entry: &AuthEntry) -> String {
    let kind = match entry {
        AuthEntry::ApiKey(_) => "api key",
        AuthEntry::Subscription(_) => "subscription",
        AuthEntry::Named(_) => "credential",
    };

    match entry.name() {
        Some(name) => format!("{kind} \"{name}\""),
        None => kind.to_owned(),
    }
}

/// Format the replacement credential, omitting its kind when it matches
/// `skipped`.
fn format_replacement(skipped: &AuthEntry, selected: &AuthEntry) -> String {
    match selected.name() {
        Some(name) if skipped.kind() == selected.kind() => format!("\"{name}\""),
        _ => format_entry(selected),
    }
}

/// Format the remaining time until `until` in its largest whole unit.
///
/// Minutes round up with a minimum of one minute; hours and days round to the
/// nearest whole unit.
fn format_reset_duration(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;

    let seconds = (until - now).num_seconds().max(0);
    let minutes = ((seconds + MINUTE - 1) / MINUTE).max(1);
    let hours = (seconds + HOUR / 2) / HOUR;
    let days = (seconds + DAY / 2) / DAY;

    let (count, unit) = if minutes < HOUR / MINUTE {
        (minutes, "minute")
    } else if hours < DAY / HOUR {
        (hours, "hour")
    } else {
        (days, "day")
    };

    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

/// Standing-condition keys for which a provider has already emitted a notice.
///
/// Clones share the underlying set across every stream opened by the provider.
#[derive(Debug, Clone, Default)]
pub(crate) struct SeenNotices(Arc<Mutex<HashSet<String>>>);

impl SeenNotices {
    /// Insert `key` and return `true` if it was not already present.
    ///
    /// `key` identifies the underlying condition rather than the formatted
    /// notice text, so notices whose wording varies (for example, by item ID or
    /// utilization percentage) can still be deduplicated by condition.
    pub(crate) fn first(&self, key: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned())
    }

    /// Record that `entry` was reported unusable for `condition`, returning
    /// `true` the first time.
    ///
    /// Keyed by entry and condition rather than notice text, so a cooldown
    /// whose remaining reset time changes between requests is reported once,
    /// while a different condition on the same entry is still reported.
    pub(crate) fn first_skip(&self, entry: &AuthEntry, condition: Condition) -> bool {
        self.first(&format!("skip:{entry}:{condition:?}"))
    }

    /// Return the notice strings to display for `skips` and `switches`,
    /// recording each reported skip.
    ///
    /// Every switch notice is returned.
    /// A skip notice is returned the first time its entry and condition occur,
    /// unless a current or earlier switch already reported that entry as
    /// exhausted.
    pub(crate) fn report(&self, skips: Vec<SkipNotice>, switches: Vec<Switch>) -> Vec<String> {
        for spent in switches
            .iter()
            .filter_map(|switch| switch.exhausted.as_ref())
        {
            self.first_skip(spent, Condition::Cooldown);
        }

        skips
            .into_iter()
            .filter(|skip| self.first_skip(&skip.entry, skip.condition))
            .map(|skip| skip.text)
            .chain(switches.into_iter().map(|switch| switch.text))
            .collect()
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
