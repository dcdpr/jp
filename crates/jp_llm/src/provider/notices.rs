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
    /// The entry's allowance is spent until a recorded reset.
    Cooldown,

    /// The provider refused the credential, and it needs a fresh login.
    Relogin,

    /// The credential cannot serve the requested model.
    ModelNotServed,

    /// The environment variable holding the API key is not set.
    KeyUnset,
}

/// A credential chain entry resolution skipped, before it knows where it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skip {
    /// The skipped entry, naming the profile a bare `subscription` resolved to.
    pub entry: AuthEntry,

    pub condition: Condition,

    /// Why the entry was skipped, as reported when the whole chain is out.
    pub reason: String,

    /// When the entry's spent allowance resets, for a [`Condition::Cooldown`].
    pub cooldown_until: Option<DateTime<Utc>>,
}

impl Skip {
    /// A skip for any condition other than a cooldown.
    pub(crate) fn new(entry: &AuthEntry, condition: Condition, reason: String) -> Self {
        Self {
            entry: entry.clone(),
            condition,
            reason,
            cooldown_until: None,
        }
    }

    /// A skip of an entry whose allowance is spent until `until`.
    pub(crate) fn cooling(entry: &AuthEntry, until: DateTime<Utc>, reason: String) -> Self {
        Self {
            cooldown_until: Some(until),
            ..Self::new(entry, Condition::Cooldown, reason)
        }
    }

    /// The notice for this skip, once resolution has landed on `landed`.
    ///
    /// A cooldown names when the allowance resets and which credential serves
    /// the request instead; any other skip states its reason.
    pub(crate) fn notice(self, landed: &AuthEntry, now: DateTime<Utc>) -> SkipNotice {
        let text = match self.cooldown_until {
            Some(until) => format!(
                "{} exhausted, resetting in {}. Using {} instead.",
                label(&self.entry),
                reset_text(until, now),
                destination(&self.entry, landed),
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

    /// The entry the request left because its allowance was spent.
    ///
    /// A later cooldown skip of this entry restates the switch, so it is not
    /// reported.
    /// A refused credential sets none: the re-login skip that follows names the
    /// command that fixes it, which the switch does not.
    pub spent: Option<AuthEntry>,
}

impl Switch {
    /// The switch away from `from` after `error`.
    pub(crate) fn new(text: String, from: &AuthEntry, error: &StreamError) -> Self {
        Self {
            text,
            spent: (!error.is_auth_rejected()).then(|| from.clone()),
        }
    }
}

/// An entry's kind in words, with the name it was given in quotes.
fn label(entry: &AuthEntry) -> String {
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

/// The credential used in place of `skipped`, named by its name alone when it
/// is the same kind.
fn destination(skipped: &AuthEntry, landed: &AuthEntry) -> String {
    match landed.name() {
        Some(name) if skipped.kind() == landed.kind() => format!("\"{name}\""),
        _ => label(landed),
    }
}

/// The time until `until`, rounded to its largest whole unit.
///
/// Minutes round up, so the shortest reading is one minute; hours and days
/// round to the nearest.
fn reset_text(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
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

    /// Record that `entry` was reported unusable for `condition`, and return
    /// `true` the first time.
    ///
    /// Keyed by the entry and condition rather than the notice text, so a
    /// cooldown whose reset reads differently on each request is reported once,
    /// while a different condition on the same entry is still reported.
    pub(crate) fn first_skip(&self, entry: &AuthEntry, condition: Condition) -> bool {
        self.first(&format!("skip:{entry}:{condition:?}"))
    }

    /// The text of the notices to show for `skips` and `switches`, recording
    /// the skips as reported.
    ///
    /// Every switch is shown.
    /// A skip is shown the first time its entry and condition come up, unless a
    /// switch shown with it or before it already reported the entry's allowance
    /// as spent.
    pub(crate) fn report(&self, skips: Vec<SkipNotice>, switches: Vec<Switch>) -> Vec<String> {
        for spent in switches.iter().filter_map(|switch| switch.spent.as_ref()) {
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
