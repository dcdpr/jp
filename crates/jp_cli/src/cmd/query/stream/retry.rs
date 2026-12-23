//! Unified stream retry logic.
//!
//! This module is the **single source of truth** for handling retryable stream
//! errors during LLM streaming.
//! It consolidates retry decisions, backoff, user notification, and state
//! flushing into one place.
//!
//! # Error Classification
//!
//! Error classification is owned by [`StreamError::is_retryable`] in `jp_llm`.
//! This module only makes the retry *decision* based on that classification and
//! the current retry budget.
//!
//! # Retry Flow
//!
//! When a retryable error occurs during streaming:
//!
//! 1. Flush any partial (unflushed) content to the `ConversationStream`
//! 2. Reset the `TurnCoordinator` for a new streaming cycle
//! 3. Print a retry notification to the terminal
//! 4. Sleep for the backoff duration
//! 5. Break the inner event loop — the outer turn loop re-enters
//!    `TurnPhase::Streaming`, rebuilds the thread (which now includes the
//!    flushed content), and creates a fresh stream
//!
//! An unusable response ([`StreamErrorKind::UnusableResponse`]) takes a
//! different path: its content is removed from the `ConversationStream` instead
//! of committed, and the request is resent once without backoff.
//!
//! [`StreamError::is_retryable`]: jp_llm::StreamError::is_retryable

use std::{
    fmt, mem,
    sync::Arc,
    time::{Duration, SystemTime},
};

use jp_config::assistant::request::RequestConfig;
use jp_conversation::ConversationStream;
use jp_llm::{StreamError, StreamErrorKind, retry::MAX_UNUSABLE_RESPONSE_RETRIES, retry_delay};
use jp_printer::{Printer, RegionStyle, StatusRegion};
use jp_workspace::ConversationMut;
use tokio::time::Instant;
use tracing::{error, warn};

use crate::{
    cmd::query::{
        interrupt::{InterruptAction, TurnInterrupts},
        turn::TurnCoordinator,
    },
    error::Error,
    signals::{InterruptNotice, SignalRouter},
};

/// How many provider-requested rebuilds a turn may attempt in a row.
///
/// Every rebuild re-sends the whole conversation, so a repair costs the round
/// count times the conversation size.
/// A repair needing more rounds than this is not worth paying for; the turn
/// reports the dead end instead.
///
/// Anthropic repairs a wedged turn in one round, and one round per affected
/// message after that.
/// Google's rejection carries no position, so its repair walks one signature
/// per round and a long conversation can exceed this, surfacing as an error
/// rather than a large bill.
///
/// The count resets once a cycle produces its first successful event, so a turn
/// that repairs, streams, and later repairs again gets a fresh allowance.
pub(crate) const MAX_CONSECUTIVE_REBUILDS: u32 = 10;

/// How often the retry notice redraws.
///
/// Its text does not change while it is up, so it only needs a heartbeat, not
/// the tenth-of-a-second cadence a ticking elapsed time asks for.
const NOTICE_INTERVAL: Duration = Duration::from_secs(1);

/// How many times the idle timeout doubles as a turn retries idle timeouts.
///
/// Two doublings put the ceiling at four times the configured window.
/// A timed-out request is resent unchanged, so it needs a longer window to
/// succeed; the ceiling bounds how long a connection that never answers can
/// hold up each remaining attempt.
const MAX_IDLE_TIMEOUT_DOUBLINGS: u32 = 2;

/// Minimum wall-clock lead over the monotonic clock for a failed attempt to be
/// excluded from the retry budget.
///
/// Set well above normal NTP clock adjustments.
const MIN_CLOCK_SKEW: Duration = Duration::from_secs(10);

/// Maximum wall-clock duration for uncounted retries without a successful
/// streaming cycle.
///
/// Prevents a turn that repeatedly fails across clock skews from retrying
/// indefinitely.
const MAX_UNCOUNTED_RETRY_SPAN: Duration = Duration::from_hours(12);

/// Paired wall-clock and monotonic-clock readings taken at the same instant.
#[derive(Debug, Clone, Copy)]
struct ClockMark {
    wall: SystemTime,
    monotonic: Instant,
}

impl ClockMark {
    fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            monotonic: Instant::now(),
        }
    }

    /// Return how far the wall clock has advanced ahead of the monotonic clock
    /// since this reading.
    ///
    /// On macOS and Linux, the monotonic clock pauses while the system is
    /// suspended, and the wall clock can also be stepped forward, so the two
    /// clocks can diverge by any amount.
    fn skew(&self) -> Duration {
        let wall = SystemTime::now()
            .duration_since(self.wall)
            .unwrap_or(Duration::ZERO);

        wall.saturating_sub(self.monotonic.elapsed())
    }
}

/// Why a provider-requested rebuild was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildRefusal {
    /// The preceding patch changed nothing, so the rebuilt request would be
    /// identical to the one the provider just rejected.
    NoProgress,

    /// The turn has rebuilt as many times in a row as it is allowed to.
    LimitReached {
        /// The allowance that was reached.
        limit: u32,
    },
}

impl fmt::Display for RebuildRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProgress => f.write_str(
                "the provider asked to rebuild the request but sent no fix that changed it, so \
                 resending would fail the same way",
            ),
            Self::LimitReached { limit } => write!(
                f,
                "the provider asked to rebuild the request {limit} times in a row without \
                 producing a usable response"
            ),
        }
    }
}

/// Tracks retry state for stream errors within a single turn.
///
/// Counts consecutive stream failures and enforces retry limits from
/// [`RequestConfig`].
/// The counter resets when a new streaming cycle produces its first successful
/// event.
pub struct StreamRetryState {
    /// Retry configuration (max retries, backoff parameters).
    config: RequestConfig,

    /// Number of consecutive stream failures without a successful cycle.
    consecutive_failures: u32,

    /// Whether any provider patch set in this cycle changed the conversation
    /// projection.
    patch_changed_projection: bool,

    /// Whether every provider patch set in this cycle strictly shrinks the
    /// projection.
    ///
    /// Accumulated rather than replaced, so a later set that shrinks cannot
    /// erase an earlier one that may not.
    patch_sets_shrink: bool,

    /// Number of consecutive provider-requested rebuilds without a successful
    /// cycle.
    consecutive_rebuilds: u32,

    /// Number of idle timeouts retried since the last successful cycle.
    ///
    /// Counted apart from `consecutive_failures` because only a timeout says
    /// the window was too short; a rate limit in between does not reset it.
    idle_timeouts: u32,

    /// Number of unusable responses since the last accepted response.
    ///
    /// [`reset`] leaves this count intact because an unusable response streams
    /// content before failing; clearing it on the first event would resend the
    /// request forever.
    ///
    /// [`reset`]: Self::reset
    unusable_responses: u32,

    /// Clock readings recorded when the current request attempt started.
    attempt_started: ClockMark,

    /// Wall-clock timestamp of the first uncounted retry since the last
    /// successful streaming cycle.
    uncounted_since: Option<SystemTime>,

    /// The status region holding the current retry notice, if one is up.
    notice: StatusRegion,
}

impl StreamRetryState {
    /// Create a new retry state from the given configuration.
    pub fn new(config: RequestConfig) -> Self {
        Self {
            config,
            consecutive_failures: 0,
            patch_changed_projection: false,
            patch_sets_shrink: true,
            consecutive_rebuilds: 0,
            idle_timeouts: 0,
            unusable_responses: 0,
            attempt_started: ClockMark::now(),
            uncounted_since: None,
            notice: StatusRegion::inert(),
        }
    }

    /// Record the clock readings for a new request attempt.
    ///
    /// Call this before sending each request so failures can measure clock skew
    /// over the duration of the attempt.
    pub fn start_attempt(&mut self) {
        self.attempt_started = ClockMark::now();
    }

    /// Reset the failure counter and retire any retry notice.
    ///
    /// Call this when the first successful LLM event arrives in a new streaming
    /// cycle.
    /// This ensures that partially successful streams (e.g. rate-limited
    /// mid-response) don't permanently consume the retry budget.
    pub fn reset(&mut self) {
        self.retire_notice();
        self.consecutive_failures = 0;
        self.patch_changed_projection = false;
        self.patch_sets_shrink = true;
        self.consecutive_rebuilds = 0;
        self.idle_timeouts = 0;
        self.uncounted_since = None;
    }

    /// Record that the provider completed a response without rejecting it.
    ///
    /// Call this when a response finishes without requesting a retry, so that
    /// each request in the turn gets its own allowance of unusable responses.
    pub fn accept_response(&mut self) {
        self.unusable_responses = 0;
    }

    /// Record an unusable response and return whether to resend its request.
    ///
    /// Setting `max_retries` to `0` disables the resend.
    fn authorize_resend(&mut self) -> bool {
        self.unusable_responses += 1;
        self.unusable_responses <= MAX_UNUSABLE_RESPONSE_RETRIES.min(self.config.max_retries)
    }

    /// Retire the retry notice, erasing its row.
    ///
    /// Call this on any path that ends the retry sequence without a successful
    /// event: a fatal error, an interrupt, or a refused rebuild.
    pub fn retire_notice(&mut self) {
        self.notice.release();
    }

    /// Record the outcome of one provider patch set.
    ///
    /// `applied` is how many events it changes in the projection, and `shrinks`
    /// whether every action in the set strictly shrinks that projection (see
    /// [`PatchAction::shrinks_projection`]).
    ///
    /// Outcomes accumulate until a rebuild consumes them, because a provider
    /// may send several patch sets before asking for the rebuild: the rebuilt
    /// request differs if any set changed the projection, and the loop only
    /// terminates if every set shrinks it.
    ///
    /// [`PatchAction::shrinks_projection`]: jp_llm::event::PatchAction::shrinks_projection
    pub fn record_patch(&mut self, applied: usize, shrinks: bool) {
        self.patch_changed_projection |= applied > 0;
        self.patch_sets_shrink &= shrinks;
    }

    /// Authorize a provider-requested rebuild, or explain why it is refused.
    ///
    /// A provider that patches the conversation and asks for a rebuild reports
    /// no error, so these attempts never reach [`handle_stream_error`] and
    /// consume no part of the stream-error budget.
    /// They are bounded two ways: each rebuild must follow a patch that made
    /// progress, which is what guarantees the loop ends, and the number in a
    /// row is capped, which keeps a terminating-but-expensive repair from
    /// running up a bill.
    ///
    /// Consumes the accumulated patch record, so one patch cannot authorize two
    /// rebuilds.
    pub fn authorize_rebuild(&mut self) -> Result<(), RebuildRefusal> {
        let changed = mem::take(&mut self.patch_changed_projection);
        let shrinks = mem::replace(&mut self.patch_sets_shrink, true);

        if !(changed && shrinks) {
            return Err(RebuildRefusal::NoProgress);
        }

        self.consecutive_rebuilds += 1;
        if self.consecutive_rebuilds > MAX_CONSECUTIVE_REBUILDS {
            return Err(RebuildRefusal::LimitReached {
                limit: MAX_CONSECUTIVE_REBUILDS,
            });
        }

        Ok(())
    }

    /// The idle timeout to apply to the next provider request, or `None` when
    /// it is disabled.
    ///
    /// Starts at `stream_idle_timeout_secs` and doubles with each retried idle
    /// timeout, up to [`MAX_IDLE_TIMEOUT_DOUBLINGS`] times.
    /// [`reset`] returns it to the configured value.
    ///
    /// The caller reads this once per request, when it wraps the new stream, so
    /// neither a timeout nor a reset changes the window of a stream already in
    /// flight.
    ///
    /// [`reset`]: Self::reset
    pub fn idle_timeout(&self) -> Option<Duration> {
        let secs = self.config.stream_idle_timeout_secs;
        if secs == 0 {
            return None;
        }

        let factor = 1 << self.idle_timeouts.min(MAX_IDLE_TIMEOUT_DOUBLINGS);
        Some(Duration::from_secs(u64::from(secs) * factor))
    }

    /// Return whether `error` should be retried.
    ///
    /// When `uncounted` is `true`, retries ignore `max_retries` for up to
    /// [`MAX_UNCOUNTED_RETRY_SPAN`] after the first uncounted retry.
    /// Setting `max_retries` to `0` disables both counted and uncounted
    /// retries.
    fn can_retry(&self, error: &StreamError, uncounted: bool) -> bool {
        if !error.is_retryable() || self.config.max_retries == 0 {
            return false;
        }

        if uncounted {
            return self.uncounted_since.is_none_or(|since| {
                SystemTime::now()
                    .duration_since(since)
                    .unwrap_or(Duration::ZERO)
                    < MAX_UNCOUNTED_RETRY_SPAN
            });
        }

        self.consecutive_failures < self.config.max_retries
    }

    /// Record a retry attempt.
    /// Must be called before sleeping.
    fn record_attempt(&mut self) {
        self.consecutive_failures += 1;
    }

    /// Compute the backoff duration for the current attempt.
    ///
    /// Uses the provider-specified `retry_after` if available (capped at
    /// `max_backoff_secs`), otherwise falls back to exponential backoff.
    /// Both carry jitter, so two sessions failing at the same moment resume at
    /// different ones.
    fn backoff_duration(&self, error: &StreamError) -> std::time::Duration {
        retry_delay(
            error.retry_after,
            self.consecutive_failures,
            u64::from(self.config.base_backoff_ms),
            u64::from(self.config.max_backoff_secs),
        )
    }

    /// Show the retry notification `msg` for the duration of the backoff.
    ///
    /// On a terminal the notice takes a status region, replacing whatever the
    /// previous attempt put there.
    /// Everywhere else it is a persistent line, so a log or a pipe keeps one
    /// entry per attempt.
    fn notify(&mut self, msg: String, printer: &Printer) {
        // Released first so successive notices replace each other on the same
        // row rather than stacking.
        self.retire_notice();

        let row = msg.clone();
        let notice = printer.status_region(RegionStyle::new(
            Duration::ZERO,
            NOTICE_INTERVAL,
            move |_, _| row.clone(),
        ));

        if notice.is_active() {
            self.notice = notice;
        } else {
            printer.eprintln(msg);
        }
    }
}

/// Whether the assistant's response continues past a flush boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseBoundary {
    /// The request is resent and the same response continues on screen, with
    /// nothing persistent rendered in between.
    Continuation,

    /// The response ends here: nothing more of it will be rendered.
    Final,
}

/// Flush buffered output and commit any unflushed partial assistant content to
/// the conversation stream.
///
/// Content sits in the coordinator's event builder until a flush or terminal
/// event reaches it, so persisting the conversation alone would drop text the
/// user already saw on screen.
/// Call this before ending a turn on any path that bypasses the coordinator's
/// own terminal handling.
///
/// `boundary` decides how the renderer treats an open reasoning region.
/// A continuation keeps the gap the region owes pending for the resent
/// request's output to resolve (the retry notification is a transient line that
/// leaves nothing behind); a final boundary closes the region with an unshaded
/// gap.
pub fn commit_partial_response(
    turn_coordinator: &mut TurnCoordinator,
    conv: &ConversationMut,
    printer: &Arc<Printer>,
    boundary: ResponseBoundary,
) {
    match boundary {
        ResponseBoundary::Continuation => turn_coordinator.flush_renderer_for_continuation(),
        ResponseBoundary::Final => turn_coordinator.flush_renderer(),
    }
    printer.flush_instant();

    let partial = turn_coordinator.peek_partial_events();
    if partial.is_empty() {
        return;
    }

    conv.update_events(|stream| {
        let mut turn = stream.current_turn_mut();
        for response in partial {
            turn = turn.add_chat_response(response);
        }
        turn.build().expect("Invalid ConversationStream state");
    });
}

/// Outcome of [`handle_stream_error`].
#[derive(Debug)]
pub enum StreamErrorOutcome {
    /// Retryable error within budget: break the inner event loop; the outer
    /// turn loop re-enters `TurnPhase::Streaming` with a fresh stream.
    Retry,

    /// Non-retryable error or retry budget exhausted: propagate.
    Fatal(Error),

    /// A Ctrl-C arrived during the backoff wait.
    /// The wait was cut short and the retry notification line cleared; the
    /// caller should run the streaming interrupt flow (the stream is dead).
    ///
    /// The press is carried out unresolved: only the caller, which runs the
    /// menu, knows whether it was answered.
    Interrupted(InterruptNotice),

    /// A client interrupt arrived during the backoff wait.
    ///
    /// The wait was cut short, the retry notification line was cleared, and the
    /// sender was notified of delivery.
    /// The caller should apply the action as a streaming interrupt.
    ClientInterrupt(InterruptAction),
}

/// Whether an agent-owned request can be rebuilt from committed history.
///
/// The agent runs tools on its own, so a call in the current turn without a
/// recorded result may already have executed side effects.
/// Rebuilding the request would ask the model to issue it again, so a turn
/// holding such a call cannot be restarted automatically.
///
/// Whether the error warrants a restart at all is a separate decision, made by
/// [`handle_stream_error`].
pub(crate) fn agent_restart_is_safe(events: &ConversationStream) -> bool {
    events
        .last_turn_events()
        .filter_map(|event| event.as_tool_call_request())
        .all(|request| events.find_tool_call_response(&request.id).is_some())
}

/// Discard an unusable response, and prepare to resend its request if `error`
/// is retryable and the allowance permits.
///
/// The response is removed from the conversation whether or not the request is
/// resent, so later requests never replay it.
/// Text that already reached the terminal stays there, so the notice is a
/// permanent line that explains why the answer starts over.
fn handle_unusable_response(
    error: StreamError,
    retry_state: &mut StreamRetryState,
    turn_coordinator: &mut TurnCoordinator,
    conv: &ConversationMut,
    printer: &Arc<Printer>,
) -> StreamErrorOutcome {
    retry_state.retire_notice();
    turn_coordinator.flush_renderer();
    printer.flush_instant();
    conv.update_events(|stream| turn_coordinator.discard_response(stream));

    if !error.is_retryable() || !retry_state.authorize_resend() {
        error!("Response unusable; not sending the request again: {error}");
        return StreamErrorOutcome::Fatal(jp_llm::Error::Stream(error).into());
    }

    warn!("Response unusable; sending the request again: {error}");
    printer.eprintln(format!(
        "⚠ {}, discarded. Sending the request again.",
        error.kind.as_str()
    ));
    turn_coordinator.prepare_continuation();
    StreamErrorOutcome::Retry
}

/// Single source of truth for handling stream errors during LLM streaming.
///
/// Decides whether to retry, flushes state, notifies the user, and waits for
/// the backoff duration.
/// A Ctrl-C during the wait cuts it short and surfaces as
/// [`StreamErrorOutcome::Interrupted`] so the interrupt menu opens immediately
/// instead of after the wait.
/// A client interrupt from `interrupts` likewise cuts the wait short and
/// returns [`StreamErrorOutcome::ClientInterrupt`].
pub async fn handle_stream_error(
    error: StreamError,
    retry_state: &mut StreamRetryState,
    turn_coordinator: &mut TurnCoordinator,
    conv: &ConversationMut,
    printer: &Arc<Printer>,
    signals: &SignalRouter,
    interrupts: &mut TurnInterrupts,
) -> StreamErrorOutcome {
    if error.kind == StreamErrorKind::CredentialChanged {
        retry_state.retire_notice();
        commit_partial_response(
            turn_coordinator,
            conv,
            printer,
            ResponseBoundary::Continuation,
        );
        turn_coordinator.prepare_retry_continuation();
        return StreamErrorOutcome::Retry;
    }

    if matches!(error.kind, StreamErrorKind::UnusableResponse { .. }) {
        return handle_unusable_response(error, retry_state, turn_coordinator, conv, printer);
    }

    // Always flush buffered renderer output and any unflushed partial content
    // to the stream BEFORE deciding whether to retry or abort. Streamed text
    // the user already saw must never be dropped just because the error turned
    // out to be fatal.
    // The retry decision does feed the flush: an aborted response ends its
    // reasoning region here, while a retry hands the region to the resent
    // request.
    //
    // If the wall clock advanced ahead of the monotonic clock during the
    // attempt (for example, while the system was suspended), the failure does
    // not reflect a provider error. Exclude it from the retry budget and leave
    // the idle timeout unchanged.
    let skew = retry_state.attempt_started.skew();
    let uncounted = skew >= MIN_CLOCK_SKEW;
    let boundary = if retry_state.can_retry(&error, uncounted) {
        ResponseBoundary::Continuation
    } else {
        ResponseBoundary::Final
    };
    commit_partial_response(turn_coordinator, conv, printer, boundary);

    if boundary == ResponseBoundary::Final {
        // Retire the notice before reporting the final error so it doesn't
        // linger on screen.
        retry_state.retire_notice();

        error!("Stream error (not retryable or max retries exceeded): {error}");
        return StreamErrorOutcome::Fatal(jp_llm::Error::Stream(error).into());
    }

    if uncounted {
        retry_state
            .uncounted_since
            .get_or_insert_with(SystemTime::now);
    } else {
        // Record the attempt (must happen before backoff calculation).
        retry_state.record_attempt();
        if error.kind == StreamErrorKind::Timeout {
            retry_state.idle_timeouts += 1;
        }
    }

    // Reset the coordinator for the next streaming cycle. The committed partial
    // response becomes continuation context in the rebuilt Thread; the Provider
    // decides how to encode it for the target model.
    turn_coordinator.prepare_retry_continuation();

    // Notify the user.
    let kind = error.kind.as_str();
    let msg = if uncounted {
        warn!(kind, clock_skew_secs = skew.as_secs(), "{error}");
        format!("⚠ {kind}, retrying…")
    } else {
        let attempt = retry_state.consecutive_failures;
        let max = retry_state.config.max_retries;
        warn!(attempt, max, kind, "{error}");
        format!("⚠ {kind}, retrying ({attempt}/{max})…")
    };
    retry_state.notify(msg, printer);

    // 5. Backoff. A Ctrl-C during the wait cuts it short: a temporary handler
    // scope (stacked above the streaming handler for the duration of the
    // wait) catches the press, so the caller can show the interrupt menu
    // immediately instead of after the wait. A client interrupt also cuts the
    // wait short, so a stop sent during a rate-limit wait is answered at once.
    let delay = retry_state.backoff_duration(&error);
    let (interrupt_guard, mut interrupt_rx) = signals.push_handler();
    let outcome = tokio::select! {
        biased;
        notice = interrupt_rx.recv() => match notice {
            Some(notice) => StreamErrorOutcome::Interrupted(notice),
            None => StreamErrorOutcome::Retry,
        },
        // `TurnInterrupts::none()` returns `None` immediately, which disables
        // this branch in `select!` and lets `sleep` complete.
        Some(action) = interrupts.next() => StreamErrorOutcome::ClientInterrupt(action),
        () = tokio::time::sleep(delay) => StreamErrorOutcome::Retry,
    };
    drop(interrupt_guard);

    if !matches!(outcome, StreamErrorOutcome::Retry) {
        retry_state.retire_notice();
    }

    outcome
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
