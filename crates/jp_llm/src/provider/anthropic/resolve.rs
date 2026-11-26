//! Anthropic credential-chain resolution.
//!
//! Walks the `providers.llm.anthropic.auth` chain in order and produces the
//! first usable route: an API key sent over HTTP, or a Claude Code login
//! reached through the ACP adapter.
//! Config-shaped problems (an entry naming no login, a malformed store, a chain
//! with no possibly-resolvable entry) are hard errors; per-entry state (a login
//! needing re-login, an active cooldown, a missing environment variable in a
//! multi-entry chain) is a skip that falls through to the next entry.
//!
//! Outcomes are recorded through the core-owned credential store
//! (`jp_credentials`): a spent profile gets a scoped cooldown, a refused one a
//! re-login marker, and the recorded state is what routes the next resolution
//! past it — a mid-turn switch and a fresh invocation share one code path.
//!
//! A request also remembers which entries it has already tried, which covers
//! what the store cannot: an `api_key` has no stored profile to mark, and a
//! best-effort write can fail.
//! Without it either would resolve again and strand the request on a credential
//! already known to be out.

use std::{collections::HashSet, mem};

use async_anthropic::errors::{UnifiedRateLimit, WindowUtilization};
use camino::Utf8PathBuf;
use chrono::{DateTime, Utc};
use jp_config::providers::llm::anthropic::{AnthropicConfig, AuthEntry};
use jp_credentials::{
    CATEGORY_LLM, CredentialSecret, CredentialStore, PROVIDER_ANTHROPIC, SCOPE_ACCOUNT,
    StoreDocument, StoreError, StoredCredential, UpdateOutcome, cooldown_until,
};
use tracing::{debug, warn};

use super::acp::Error as AcpError;
use crate::{
    credential::Credential,
    error::StreamError,
    provider::{api_key_chain, notices::SeenNotices},
};

/// Errors from walking the credential chain.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    /// ACP selection failed before a request could be sent.
    #[error(transparent)]
    Acp(#[from] AcpError),
    #[error(transparent)]
    Store(#[from] StoreError),

    /// The single-entry `["api_key"]` chain with its environment variable
    /// unset.
    #[error("Missing environment variable: {0}")]
    MissingEnv(String),

    /// An `api_key` entry naming a key that `api_key_env` does not configure.
    #[error(transparent)]
    ApiKeyEnv(#[from] jp_config::types::api_key_env::ApiKeyEnvError),

    /// A bare name that both an API key and a subscription answer to.
    #[error(
        "`{name}` names both an API key and a subscription; write `api_key:{name}` or \
         `subscription:{name}`"
    )]
    AmbiguousName {
        /// The name written in the chain.
        name: String,
    },

    /// A bare name that nothing answers to.
    #[error(
        "no credential named `{name}`{}{}",
        if .keys.is_empty() { String::new() } else { format!(" (API keys: {})", .keys.join(", ")) },
        if .subscriptions.is_empty() {
            String::new()
        } else {
            format!(" (subscriptions: {})", .subscriptions.join(", "))
        }
    )]
    UnknownName {
        /// The name written in the chain.
        name: String,

        /// Every configured API key name.
        keys: Vec<String>,

        /// Every stored subscription name.
        subscriptions: Vec<String>,
    },

    /// Every chain entry was skipped.
    #[error(
        "no usable credential in the providers.llm.anthropic.auth chain: {}",
        reasons.join("; ")
    )]
    ChainExhausted {
        /// Why each chain entry was skipped, in chain order.
        reasons: Vec<String>,
    },
}

/// The chain entry a resolution landed on, and which stored credential backed
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Selected {
    /// The entry, with a bare `subscription` normalized to the profile it
    /// resolved to.
    pub entry: AuthEntry,

    /// The generation the stored profile held when this resolution read it.
    ///
    /// `None` for an entry with no stored profile behind it (`api_key`).
    /// Guarded writes carry it, so an outcome recorded for this credential
    /// cannot land on one that replaced it in the meantime.
    pub generation: Option<u64>,
}

/// A resolved request route and the chain entry that selected it.
#[derive(Debug)]
pub(super) struct Attempt {
    /// The request implementation, carrying a credential only for HTTP.
    pub route: Route,

    /// Which chain entry produced the credential.
    ///
    /// `None` when the credential was injected directly instead of resolved
    /// from the chain, in which case there is no chain to advance.
    pub selected: Option<Selected>,

    /// User-facing notices for skipped entries, surfaced as chrome.
    pub notices: Vec<String>,

    /// The notice announcing that a failed request moved onto this credential.
    ///
    /// Kept apart from `notices` because a switch is a new event each time it
    /// happens, while a skip restates the same standing condition.
    pub switch: Option<String>,

    /// Chain entries this request has already tried and had fail.
    ///
    /// Resolution skips them.
    /// Without it, an entry whose failure leaves no trace in the store — an
    /// `api_key`, or a profile whose cooldown could not be written — resolves
    /// again on the next walk and strands the request on a credential already
    /// known to be out.
    tried: HashSet<AuthEntry>,
}

impl Attempt {
    /// An attempt over a credential handed in rather than resolved.
    ///
    /// There is no chain behind it, so there is nothing to advance to and no
    /// stored profile to record an outcome against.
    pub(super) fn injected(credential: Credential) -> Self {
        Self {
            route: Route::Http(credential),
            selected: None,
            notices: vec![],
            switch: None,
            tried: HashSet::new(),
        }
    }

    /// Drain and return the notices to surface for this attempt.
    ///
    /// Skip notices already present in `seen` are filtered out; the switch
    /// notice is always retained.
    pub(super) fn take_notices(&mut self, seen: &SeenNotices) -> Vec<String> {
        let mut notices: Vec<String> = mem::take(&mut self.notices)
            .into_iter()
            .filter(|notice| seen.first(notice))
            .collect();

        notices.extend(self.switch.take());
        notices
    }

    /// Log and drain this attempt's notices as warnings without marking them as
    /// seen.
    ///
    /// Used by requests without an event stream (such as model lookup), so a
    /// subsequent stream request on the same provider still emits any skip
    /// notices to the user.
    pub(super) fn log_notices(&mut self) {
        let skips = mem::take(&mut self.notices);
        for notice in skips.into_iter().chain(self.switch.take()) {
            warn!("{notice}");
        }
    }
}

/// The selected request implementation and its authentication material.
#[derive(Debug)]
pub(super) enum Route {
    /// An API key sent over HTTP.
    Http(Credential),
    /// Authentication is owned by Claude Code, not by JP's token store.
    Acp(Option<Utf8PathBuf>),
}

/// Whether resolving this chain requires consulting JP's credential store.
///
/// A named entry may select a registered login; an unnamed `subscription` uses
/// Claude Code's inherited login and needs nothing from the store.
pub(super) fn needs_store(config: &AnthropicConfig) -> bool {
    config.auth.iter().any(|entry| match entry {
        AuthEntry::ApiKey(_) | AuthEntry::Subscription(None) => false,
        AuthEntry::Subscription(Some(_)) | AuthEntry::Named(_) => true,
    })
}

/// Check that some entry of the chain could resolve, without any network use.
///
/// # Errors
///
/// Returns an error when the chain, the store, or one of their entries is
/// config-shaped-broken, or when no chain entry can resolve.
pub(super) fn preflight(
    config: &AnthropicConfig,
    store: Option<&CredentialStore>,
    model: &str,
    now: DateTime<Utc>,
) -> Result<(), ResolveError> {
    let snapshot = store.map(CredentialStore::load).transpose()?;
    walk_chain(config, snapshot.as_ref(), model, now, &HashSet::new()).map(drop)
}

/// Resolve the first usable route in the chain.
///
/// The store is only read for subscription entries, so the default
/// `["api_key"]` chain works without touching the store at all.
pub(super) fn resolve(
    config: &AnthropicConfig,
    store: Option<&CredentialStore>,
    model: &str,
    now: DateTime<Utc>,
) -> Result<Attempt, ResolveError> {
    resolve_skipping(config, store, model, now, HashSet::new())
}

/// Resolve the chain, ignoring the entries in `tried`.
fn resolve_skipping(
    config: &AnthropicConfig,
    store: Option<&CredentialStore>,
    model: &str,
    now: DateTime<Utc>,
    tried: HashSet<AuthEntry>,
) -> Result<Attempt, ResolveError> {
    let snapshot = store.map(CredentialStore::load).transpose()?;
    let (route, selected, notices) = walk_chain(config, snapshot.as_ref(), model, now, &tried)?;

    debug!(
        entry = %selected.entry,
        acp = matches!(route, Route::Acp(_)),
        model,
        skipped = notices.len(),
        "Resolved Anthropic request route."
    );

    Ok(Attempt {
        route,
        selected: Some(selected),
        notices,
        switch: None,
        tried,
    })
}

/// Move to the next usable credential after `error`.
///
/// Records why `spent` is out (a scoped cooldown, or a re-login marker) and
/// re-resolves the chain; the recorded state is what makes resolution skip the
/// spent entry.
/// The returned attempt carries the switch notice, alongside any skip notices
/// resolution produced.
///
/// Returns `None` when the chain has nothing further to offer, which the caller
/// surfaces as the original, now-terminal error.
pub(super) fn advance(
    config: &AnthropicConfig,
    store: Option<&CredentialStore>,
    spent: &Attempt,
    error: &StreamError,
    model: &str,
    now: DateTime<Utc>,
) -> Option<Attempt> {
    let selected = spent.selected.as_ref()?;

    // A named ACP login without a registered profile is a directory mapping:
    // JP keeps no state for it, so there is no cooldown to record and nothing
    // to route the next resolution past it. Advancing would just land on it
    // again in the next invocation.
    if matches!(selected.entry, AuthEntry::Subscription(Some(_))) && selected.generation.is_none() {
        return None;
    }

    record_outcome(store, selected, error, now);

    // Whether or not the store took the record, this entry is out for the rest
    // of the request. Carrying that in memory is what lets an `api_key` — which
    // has no stored profile to cool down — fall through to a profile behind it,
    // and what keeps a failed store write from stranding the request on a
    // credential already known to be spent.
    let mut tried = spent.tried.clone();
    tried.insert(selected.entry.clone());

    // Re-resolution reads the state just recorded against the same instant,
    // so a cooldown that starts now is already in effect for this walk.
    // An exhausted chain is not a new failure to report: the caller surfaces
    // the error that prompted the switch.
    let mut attempt = match resolve_skipping(config, store, model, now, tried) {
        Ok(attempt) => attempt,
        Err(error) => {
            debug!(%error, "Credential chain exhausted after a failed request.");
            return None;
        }
    };

    attempt.switch = Some(switch_notice(
        error,
        &selected.entry,
        attempt.selected.as_ref().map(|next| &next.entry),
    ));

    Some(attempt)
}

/// Whether a fresh resolution lands on the entry `next` selected.
///
/// A request rebuilt from scratch resolves the chain again without the entries
/// the failed request tried, so it reaches `next` only when the store records
/// why every entry before it is out.
/// An unnamed ACP login, an `api_key`, or a profile whose outcome could not be
/// written leaves no such record, and the rebuild would land on the spent
/// credential again.
///
/// Reads the store only.
pub(super) fn switch_persists(
    config: &AnthropicConfig,
    store: Option<&CredentialStore>,
    next: &Attempt,
    model: &str,
    now: DateTime<Utc>,
) -> bool {
    let Some(expected) = next.selected.as_ref() else {
        return false;
    };
    let snapshot = match store.map(CredentialStore::load).transpose() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            warn!(%error, "Could not read the credential store to confirm a switch.");
            return false;
        }
    };

    walk_chain(config, snapshot.as_ref(), model, now, &HashSet::new())
        .is_ok_and(|(_, selected, _)| selected.entry == expected.entry)
}

/// Persist why the spent credential cannot serve the request.
///
/// Failed writes are reported.
/// Re-resolution leaves the failure terminal if the persisted state cannot move
/// the chain to a different credential.
fn record_outcome(
    store: Option<&CredentialStore>,
    spent: &Selected,
    error: &StreamError,
    now: DateTime<Utc>,
) {
    // Only a stored profile has state to record against.
    let (AuthEntry::Subscription(Some(profile)), Some(generation)) =
        (&spent.entry, spent.generation)
    else {
        return;
    };
    let Some(store) = store else {
        return;
    };

    let result = if error.is_auth_rejected() {
        store.mark_needs_relogin(CATEGORY_LLM, PROVIDER_ANTHROPIC, profile, generation)
    } else {
        let scope = error.quota_scope.as_deref().unwrap_or(SCOPE_ACCOUNT);
        let until = cooldown_until(error.quota_reset, now);
        debug!(profile, scope, %until, "Recording quota cooldown.");
        store.record_cooldown(
            CATEGORY_LLM,
            PROVIDER_ANTHROPIC,
            profile,
            generation,
            scope,
            until,
        )
    };

    report_write(profile, result);
}

/// Log what a guarded write to a stored profile did.
///
/// Every outcome is survivable: the request has already failed and is moving
/// on, and the record only shapes what the next resolution sees.
fn report_write(profile: &str, result: Result<UpdateOutcome, StoreError>) {
    match result {
        Ok(UpdateOutcome::Updated) => {}
        Ok(UpdateOutcome::Missing) => warn!(
            profile,
            "Credential profile vanished before its state was recorded."
        ),
        Ok(UpdateOutcome::Superseded) => debug!(
            profile,
            "Profile was replaced by a login while this request ran; its outcome is not the new \
             credential's."
        ),
        Err(error) => warn!(%error, profile, "Could not record credential state."),
    }
}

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

/// The one-line notice announcing a credential switch.
fn switch_notice(error: &StreamError, from: &AuthEntry, to: Option<&AuthEntry>) -> String {
    let reason = if error.is_auth_rejected() {
        "rejected"
    } else if error.kind == crate::StreamErrorKind::SubscriptionExhausted {
        "limit reached"
    } else {
        "quota exhausted"
    };

    match to {
        Some(to) => format!("{} {reason}, continuing with {}", label(from), label(to)),
        None => format!("{} {reason}, no more alternatives, aborting", label(from)),
    }
}

/// How a chain entry reads in a notice: its kind in words, plus the credential
/// it names.
fn label(entry: &AuthEntry) -> String {
    let kind = match entry {
        AuthEntry::ApiKey(_) => "api key",
        AuthEntry::Subscription(_) => "subscription",
        AuthEntry::Named(_) => "credential",
    };

    match entry.name() {
        Some(name) => format!("{kind} ({name})"),
        None => kind.to_owned(),
    }
}

/// Walk the chain and return the first usable route, the entry that produced
/// it, and the notices for entries skipped along the way.
fn walk_chain(
    config: &AnthropicConfig,
    store: Option<&StoreDocument>,
    model: &str,
    now: DateTime<Utc>,
    tried: &HashSet<AuthEntry>,
) -> Result<(Route, Selected, Vec<String>), ResolveError> {
    let mut notices = vec![];
    let mut reasons = vec![];

    for entry in &config.auth {
        // Settled here rather than in config, which sees neither source.
        let owned;
        let entry = match entry {
            AuthEntry::Named(name) => {
                owned = classify(config, store, name)?;
                &owned
            }
            entry => entry,
        };

        match entry {
            AuthEntry::ApiKey(name) => {
                if tried.contains(entry) {
                    skip(
                        &mut notices,
                        &mut reasons,
                        format!("{entry}: already tried for this request"),
                    );
                    continue;
                }

                // A name no key answers to is a config mistake, not a
                // credential to fall past: the next entry would bill a
                // different key.
                let variables = config
                    .api_key_env
                    .variables(name.as_deref())
                    .map_err(ResolveError::ApiKeyEnv)?;

                if let Some(key) = api_key_chain::read_first_key(variables) {
                    return Ok((
                        Route::Http(Credential::ApiKey(key)),
                        Selected {
                            entry: entry.clone(),
                            generation: None,
                        },
                        notices,
                    ));
                }

                // Under the single-entry default chain, a missing key is
                // the same failure it was before chains existed.
                let variable = api_key_chain::describe_variables(variables);
                if config.auth.len() == 1 {
                    return Err(ResolveError::MissingEnv(variable));
                }

                skip(
                    &mut notices,
                    &mut reasons,
                    format!("{entry}: environment variable {variable} is not set"),
                );
            }

            AuthEntry::Subscription(name) => {
                // Claude Code owns this login's tokens, so there is nothing
                // to refresh. A registered login is still a stored profile:
                // its cooldowns and re-login marker gate it, and its
                // generation guards what a failed request records against it.
                let directory = acp_directory(config, store, name.as_deref())?;

                if tried.contains(entry) {
                    skip(
                        &mut notices,
                        &mut reasons,
                        format!("{entry}: already tried for this request"),
                    );
                    continue;
                }

                let registered = name
                    .as_deref()
                    .and_then(|profile| {
                        store
                            .and_then(|store| store.profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC))
                            .and_then(|profiles| profiles.get_key_value(profile))
                    })
                    .filter(|(_, stored)| {
                        matches!(stored.secret, CredentialSecret::External { .. })
                    });

                if let Some((profile, stored)) = registered
                    && let Some(reason) = unavailable_reason(profile, stored, model, now)
                {
                    skip(&mut notices, &mut reasons, reason);
                    continue;
                }

                return Ok((
                    Route::Acp(directory),
                    Selected {
                        entry: entry.clone(),
                        generation: registered.map(|(_, stored)| stored.generation),
                    },
                    notices,
                ));
            }

            AuthEntry::Named(_) => unreachable!("classified above"),
        }
    }

    Err(ResolveError::ChainExhausted { reasons })
}

/// Why a stored profile cannot serve a request right now, if it cannot.
fn unavailable_reason(
    profile: &str,
    stored: &StoredCredential,
    model: &str,
    now: DateTime<Utc>,
) -> Option<String> {
    if stored.needs_relogin {
        return Some(format!(
            "subscription:{profile} needs re-login; run `jp provider llm auth login anthropic \
             --name {profile}`"
        ));
    }
    stored.active_cooldown(model, now).map(|(scope, until)| {
        format!("subscription:{profile} cooling down until {until} ({scope})")
    })
}

/// The Claude Code configuration directory a named ACP subscription uses.
///
/// `None` for the bare entry, which uses Claude Code's active login.
/// A registered login and an `acp_config_dirs` mapping may both name the
/// directory, but must agree.
fn acp_directory(
    config: &AnthropicConfig,
    store: Option<&StoreDocument>,
    name: Option<&str>,
) -> Result<Option<Utf8PathBuf>, AcpError> {
    let Some(name) = name else {
        return Ok(None);
    };
    let registered = store
        .and_then(|store| store.profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC))
        .and_then(|profiles| profiles.get(name))
        .and_then(|credential| match &credential.secret {
            CredentialSecret::External { directory } => Some(directory.clone()),
            _ => None,
        });
    let configured = config.acp_config_dirs.get(name).map(Utf8PathBuf::from);
    if let (Some(registered), Some(configured)) = (&registered, &configured)
        && registered != configured
    {
        return Err(AcpError::ConflictingDirectory {
            name: name.to_owned(),
        });
    }
    let directory = registered
        .or(configured)
        .ok_or_else(|| AcpError::NamedSubscription {
            name: name.to_owned(),
        })?;
    if !directory.is_absolute() {
        return Err(AcpError::InvalidConfigDirectory {
            name: name.to_owned(),
            directory,
        });
    }
    Ok(Some(directory))
}

/// Decide which kind of credential a bare name refers to.
///
/// A name both an API key and a subscription answer to is an error, not a
/// guess.
fn classify(
    config: &AnthropicConfig,
    store: Option<&StoreDocument>,
    name: &str,
) -> Result<AuthEntry, ResolveError> {
    let keys = config.api_key_env.names();
    let mut subscriptions: Vec<&str> = config
        .acp_config_dirs
        .keys()
        .map(String::as_str)
        .chain(
            store
                .and_then(|store| store.profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC))
                .into_iter()
                .flat_map(|profiles| profiles.iter())
                .filter(|(_, credential)| {
                    matches!(credential.secret, CredentialSecret::External { .. })
                })
                .map(|(name, _)| name.as_str()),
        )
        .collect();

    subscriptions.sort_unstable();
    subscriptions.dedup();
    match (keys.contains(&name), subscriptions.contains(&name)) {
        (true, false) => Ok(AuthEntry::ApiKey(Some(name.to_owned()))),
        (false, true) => Ok(AuthEntry::Subscription(Some(name.to_owned()))),
        (true, true) => Err(ResolveError::AmbiguousName {
            name: name.to_owned(),
        }),
        (false, false) => Err(ResolveError::UnknownName {
            name: name.to_owned(),
            keys: keys.iter().map(|name| (*name).to_owned()).collect(),
            subscriptions: subscriptions
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        }),
    }
}

/// Record a skipped entry as both a chrome notice and an exhaustion reason.
fn skip(notices: &mut Vec<String>, reasons: &mut Vec<String>, reason: String) {
    debug!("Skipping credential chain entry: {reason}");
    notices.push(format!("skipping {reason}"));
    reasons.push(reason);
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
