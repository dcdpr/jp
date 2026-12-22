use std::{sync::Arc, time::Duration};

use datetime_literal::datetime;
use jp_config::{
    AppConfig,
    assistant::request::{CachePolicy, MaxResponseBytes, RequestConfig},
};
use jp_conversation::{
    Conversation,
    event::{ChatRequest, ChatResponse, ConversationEvent, ToolCallRequest, ToolCallResponse},
};
use jp_llm::{StreamError, event::Event};
use jp_printer::{OutputFormat, Printer, SharedBuffer, TerminalCapability};
use jp_workspace::{ConversationLock, Workspace};
use serde_json::Map;
use tokio::time::Instant;

use super::*;
use crate::{
    cmd::query::{
        interrupt::{StreamingInterruptResult, apply_streaming_interrupt},
        turn::TurnPhase,
    },
    signals::tests::test_support::{detached_router, test_router},
};

fn make_retry_state(max_retries: u32) -> StreamRetryState {
    let config = RequestConfig {
        max_retries,
        base_backoff_ms: 1, // 1ms for fast tests
        max_backoff_secs: 1,
        stream_idle_timeout_secs: 120,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    };
    StreamRetryState::new(config)
}

fn make_turn_coordinator() -> TurnCoordinator {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    )
}

/// Create a coordinator that shares its printer with the caller, so a test can
/// read what the renderer wrote.
fn make_turn_coordinator_with_output() -> (TurnCoordinator, Arc<Printer>, SharedBuffer) {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    (coordinator, printer, out)
}

/// Create a workspace with a single conversation and return a test lock.
fn make_test_lock() -> (Workspace, ConversationLock) {
    let config = Arc::new(AppConfig::new_test());
    let mut workspace = Workspace::in_memory(camino::Utf8PathBuf::new());
    let id = workspace.create_conversation(Conversation::default(), config);
    let handle = workspace.acquire_conversation(&id).unwrap();
    let lock = workspace.test_lock(handle);
    (workspace, lock)
}

#[test]
fn agent_restart_requires_committed_tool_results() {
    let mut events = ConversationStream::new_test();
    assert!(agent_restart_is_safe(&events));
    let timestamp = datetime!(2026-07-03 12:00:00 Z);
    events.extend([ConversationEvent::new(
        ToolCallRequest::new("call-fixed".into(), "write".into(), Map::new()),
        timestamp,
    )]);
    assert!(!agent_restart_is_safe(&events));
    events.extend([ConversationEvent::new(
        ToolCallResponse {
            id: "call-fixed".into(),
            result: Ok("written".into()),
        },
        timestamp,
    )]);
    assert!(agent_restart_is_safe(&events));
}

fn make_retry_state_with_idle(stream_idle_timeout_secs: u32) -> StreamRetryState {
    StreamRetryState::new(RequestConfig {
        max_retries: 5,
        base_backoff_ms: 1,
        max_backoff_secs: 1,
        stream_idle_timeout_secs,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    })
}

/// Feed one error through the production retry path and require a retry.
async fn retry_after(error: StreamError, retry_state: &mut StreamRetryState) {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    let result = handle_stream_error(
        error,
        retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &detached_router(),
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Retry), "{result:?}");
}

// A request that timed out before its first token is resent unchanged, so the
// same window would fail it the same way. Gemini writing an 8k-token tool call
// against a 330k-token prompt took 80s to send anything, and six attempts at
// 60s each all failed.
#[tokio::test]
async fn idle_timeout_doubles_after_each_timeout_up_to_four_times() {
    let mut state = make_retry_state_with_idle(60);
    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(1)));

    retry_after(StreamError::timeout("silent"), &mut state).await;
    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(2)));

    retry_after(StreamError::timeout("silent"), &mut state).await;
    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(4)));

    retry_after(StreamError::timeout("silent"), &mut state).await;
    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(4)));
}

// A rate limit or a 503 says nothing about how long the response takes to
// start, so it leaves the window alone.
#[tokio::test]
async fn idle_timeout_ignores_errors_other_than_timeouts() {
    let mut state = make_retry_state_with_idle(60);

    retry_after(StreamError::transient("503"), &mut state).await;
    retry_after(StreamError::rate_limit(None), &mut state).await;

    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(1)));
}

#[tokio::test]
async fn idle_timeout_returns_to_configured_value_after_success() {
    let mut state = make_retry_state_with_idle(60);
    retry_after(StreamError::timeout("silent"), &mut state).await;
    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(2)));

    state.reset();

    assert_eq!(state.idle_timeout(), Some(Duration::from_mins(1)));
}

#[tokio::test]
async fn disabled_idle_timeout_stays_disabled_after_timeouts() {
    let mut state = make_retry_state_with_idle(0);
    assert_eq!(state.idle_timeout(), None);

    // A disabled timeout cannot fire, but a provider can still report one.
    retry_after(StreamError::timeout("silent"), &mut state).await;

    assert_eq!(state.idle_timeout(), None);
}

fn skewed_attempt(skew: Duration) -> ClockMark {
    ClockMark {
        wall: SystemTime::now() - skew,
        monotonic: Instant::now(),
    }
}

/// Feed `error` through the production retry path, returning the outcome and
/// captured stderr output.
async fn handle_error(
    error: StreamError,
    retry_state: &mut StreamRetryState,
) -> (StreamErrorOutcome, String) {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    let outcome = handle_stream_error(
        error,
        retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &detached_router(),
        &mut TurnInterrupts::none(),
    )
    .await;

    printer.flush();
    let stderr = err.lock().clone();
    (outcome, stderr)
}

// When the process is suspended during an attempt, the failure does not
// indicate a provider error. Counting those attempts would exhaust the retry
// budget and fail the turn even though the provider never failed a request.
#[tokio::test]
async fn failure_across_clock_skew_spends_no_retry_budget() {
    let mut retry_state = make_retry_state_with_idle(60);
    for _ in 0..5 {
        retry_state.record_attempt();
    }
    retry_state.attempt_started = skewed_attempt(Duration::from_mins(15));

    let (outcome, stderr) = handle_error(
        StreamError::timeout("no activity from provider for 900s"),
        &mut retry_state,
    )
    .await;

    assert!(matches!(outcome, StreamErrorOutcome::Retry), "{outcome:?}");
    assert_eq!(retry_state.consecutive_failures, 5);
    assert_eq!(retry_state.idle_timeout(), Some(Duration::from_mins(1)));
    assert_eq!(stderr, "⚠ Timeout, retrying…\n");
}

// Clock skew below MIN_CLOCK_SKEW (such as an NTP adjustment) counts against
// the retry budget.
#[tokio::test]
async fn failure_across_small_clock_skew_counts() {
    let mut retry_state = make_retry_state_with_idle(60);
    retry_state.attempt_started = skewed_attempt(Duration::from_secs(5));

    let (outcome, stderr) = handle_error(StreamError::timeout("silent"), &mut retry_state).await;

    assert!(matches!(outcome, StreamErrorOutcome::Retry), "{outcome:?}");
    assert_eq!(retry_state.consecutive_failures, 1);
    assert_eq!(stderr, "⚠ Timeout, retrying (1/5)…\n");
}

#[tokio::test]
async fn uncounted_retries_end_twelve_hours_after_the_first() {
    let mut retry_state = make_retry_state_with_idle(60);
    retry_state.uncounted_since = Some(SystemTime::now() - Duration::from_hours(12));
    retry_state.attempt_started = skewed_attempt(Duration::from_mins(15));

    let (outcome, _) = handle_error(StreamError::timeout("silent"), &mut retry_state).await;

    assert!(
        matches!(outcome, StreamErrorOutcome::Fatal(_)),
        "{outcome:?}"
    );
}

#[test]
fn reset_restarts_the_uncounted_retry_span() {
    let mut state = make_retry_state(3);
    state.uncounted_since = Some(SystemTime::now() - Duration::from_hours(12));
    assert!(!state.can_retry(&StreamError::transient("test"), true));

    state.reset();
    assert!(state.can_retry(&StreamError::transient("test"), true));
}

#[test]
fn can_retry_retryable_within_budget() {
    let state = make_retry_state(3);
    assert!(state.can_retry(&StreamError::transient("test"), false));
}

#[test]
fn cannot_retry_non_retryable() {
    let state = make_retry_state(3);
    assert!(!state.can_retry(&StreamError::other("test"), false));
    assert!(!state.can_retry(&StreamError::other("test"), true));
}

#[test]
fn cannot_retry_when_budget_exhausted() {
    let mut state = make_retry_state(2);
    state.record_attempt();
    state.record_attempt();
    assert!(!state.can_retry(&StreamError::transient("test"), false));
}

#[test]
fn reset_clears_failure_count() {
    let mut state = make_retry_state(2);
    state.record_attempt();
    state.record_attempt();
    assert!(!state.can_retry(&StreamError::transient("test"), false));

    state.reset();
    assert!(state.can_retry(&StreamError::transient("test"), false));
}

// A terminal on stderr says nothing about what is consuming it: `jp -F json
// query ... 2> >(jq .)` leaves stderr a tty while a parser reads the chrome. A
// status region has no record form, so JSON output takes the permanent-line
// path and the notification stays parseable.
//
// The terminal is declared interactive so the format is the only thing
// refusing the region — otherwise this would pass on the piped-stderr default
// and prove nothing.
#[test]
fn json_retry_notification_is_a_record_even_on_a_tty() {
    let (printer, _out, err) = Printer::memory(OutputFormat::Json);
    let printer = printer.with_terminal(TerminalCapability::interactive(Some(80)));
    let mut state = StreamRetryState::new(RequestConfig {
        max_retries: 3,
        base_backoff_ms: 1,
        max_backoff_secs: 1,
        stream_idle_timeout_secs: 120,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    });

    state.notify("⚠ rate_limit, retrying (1/3)…".to_owned(), &printer);
    printer.flush();

    assert_eq!(
        *err.lock(),
        "{\"message\":\"⚠ rate_limit, retrying (1/3)…\"}\n"
    );
    // Nothing was claimed, so there is no row for a later release to erase.
    assert!(!state.notice.is_active());
}

#[test]
fn backoff_uses_retry_after_when_present() {
    let config = RequestConfig {
        max_retries: 3,
        base_backoff_ms: 1,
        max_backoff_secs: 120,
        stream_idle_timeout_secs: 120,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    };
    let state = StreamRetryState::new(config);
    let err = StreamError::rate_limit(Some(Duration::from_secs(42)));

    assert_within_jitter_window(state.backoff_duration(&err), Duration::from_secs(42));
}

#[test]
fn backoff_caps_retry_after_at_max_backoff() {
    let state = make_retry_state(3); // max_backoff_secs = 1
    let err = StreamError::rate_limit(Some(Duration::from_mins(5)));

    assert_within_jitter_window(state.backoff_duration(&err), Duration::from_secs(1));
}

/// The window a jittered delay is allowed to land in: at least the base, and
/// less than a quarter above it.
fn assert_within_jitter_window(actual: Duration, base: Duration) {
    let ceiling = base + base / 4;
    assert!(
        actual >= base && actual < ceiling,
        "{actual:?} outside [{base:?}, {ceiling:?})"
    );
}

#[test]
fn backoff_uses_exponential_when_no_retry_after() {
    let mut state = make_retry_state(3);
    state.record_attempt();
    let err = StreamError::transient("test");
    let duration = state.backoff_duration(&err);
    // Should be > 0 (base_backoff_ms=1, attempt=1)
    assert!(duration.as_millis() > 0);
}

#[tokio::test]
async fn retryable_error_breaks_for_retry() {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(3);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    let router = detached_router();
    let error = StreamError::transient("server overloaded");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Retry));
    assert_eq!(retry_state.consecutive_failures, 1);

    // Should have printed a retry notification to stderr
    printer.flush();
    let output = err.lock();
    assert!(
        output.contains("Server error, retrying"),
        "Should notify user on stderr. Output: {output}"
    );
}

#[tokio::test]
async fn non_retryable_error_returns_error() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(3);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();

    let router = detached_router();
    let error = StreamError::other("auth failure");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Fatal(_)));
    assert_eq!(retry_state.consecutive_failures, 0); // not incremented
}

#[tokio::test]
async fn budget_exhausted_returns_error() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(1);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();

    // First attempt exhausts budget
    retry_state.record_attempt();

    let router = detached_router();
    let error = StreamError::transient("still broken");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Fatal(_)));
}

#[tokio::test]
async fn partial_content_flushed_on_retry() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(3);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    // Simulate partial content accumulated in the event builder
    conv.update_events(|stream| {
        turn_coordinator.handle_event(stream, Event::message(0, "Hello "));
        turn_coordinator.handle_event(stream, Event::message(0, "world"));
    });

    // Verify partial content exists before the error
    let partial = turn_coordinator.peek_partial_events();
    assert_eq!(partial.len(), 1);
    assert!(
        matches!(&partial[0], ChatResponse::Message { message } if message == "Hello world"),
        "got {partial:?}"
    );

    let router = detached_router();
    let error = StreamError::connect("connection reset");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Retry));

    // Partial content should have been flushed to the conversation stream
    let has_response = conv.events().iter().any(|e| {
        e.as_chat_response().is_some_and(
            |r| matches!(r, ChatResponse::Message { message } if message == "Hello world"),
        )
    });
    assert!(
        has_response,
        "Partial content should be flushed to ConversationStream"
    );

    // TurnCoordinator should be reset for a new cycle
    assert_eq!(turn_coordinator.peek_partial_events(), [] as [ChatResponse;
        0]);
}

#[tokio::test]
async fn partial_content_flushed_on_abort() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(3);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    conv.update_events(|stream| {
        turn_coordinator.handle_event(stream, Event::message(0, "Hello "));
        turn_coordinator.handle_event(stream, Event::message(0, "world"));
    });

    // A non-retryable error aborts the turn, but partial content must still be
    // flushed so streamed work isn't lost.
    let router = detached_router();
    let error = StreamError::other("auth failure");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Fatal(_)));

    let has_response = conv.events().iter().any(|e| {
        e.as_chat_response().is_some_and(
            |r| matches!(r, ChatResponse::Message { message } if message == "Hello world"),
        )
    });
    assert!(
        has_response,
        "Partial content should be flushed to ConversationStream even on abort"
    );
}

/// The rejected response is announced on stderr, because its text stays on the
/// terminal while the answer starts over.
#[tokio::test]
async fn unusable_response_is_announced_and_resent_once() {
    let mut retry_state = make_retry_state(3);

    let (first, stderr) = handle_error(
        StreamError::unusable_response("schema not matched"),
        &mut retry_state,
    )
    .await;
    // The resent response starts streaming before it is rejected too.
    retry_state.reset();
    let (second, _) = handle_error(
        StreamError::unusable_response("schema not matched"),
        &mut retry_state,
    )
    .await;

    assert!(matches!(first, StreamErrorOutcome::Retry), "{first:?}");
    assert_eq!(
        stderr,
        "⚠ Unusable response, discarded. Sending the request again.\n"
    );
    assert!(matches!(second, StreamErrorOutcome::Fatal(_)), "{second:?}");
    assert_eq!(retry_state.consecutive_failures, 0);
}

/// A provider that already made attempts of its own reports the response as not
/// retryable.
#[tokio::test]
async fn unusable_response_is_not_resent_when_the_provider_gave_up() {
    let mut retry_state = make_retry_state(3);

    let (outcome, stderr) = handle_error(
        StreamError::new(
            StreamErrorKind::UnusableResponse { retryable: false },
            "no structured result",
        ),
        &mut retry_state,
    )
    .await;

    assert!(
        matches!(outcome, StreamErrorOutcome::Fatal(_)),
        "{outcome:?}"
    );
    assert_eq!(stderr, "");
}

#[tokio::test]
async fn unusable_response_is_not_resent_when_retries_are_disabled() {
    let mut retry_state = make_retry_state(0);

    let (outcome, stderr) = handle_error(
        StreamError::unusable_response("schema not matched"),
        &mut retry_state,
    )
    .await;

    assert!(
        matches!(outcome, StreamErrorOutcome::Fatal(_)),
        "{outcome:?}"
    );
    assert_eq!(stderr, "");
}

#[tokio::test]
async fn retry_without_partial_content_still_works() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_retry_state(3);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    // No partial content — error happens before any events
    assert_eq!(turn_coordinator.peek_partial_events(), [] as [ChatResponse;
        0]);

    let router = detached_router();
    let error = StreamError::transient("503 Service Unavailable");
    let result = handle_stream_error(
        error,
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    // Should still break for retry, even without partial content
    assert!(
        matches!(result, StreamErrorOutcome::Retry),
        "Should retry even without partial content"
    );
}

/// A fatal error ends the response, so the gap the interrupted reasoning block
/// owes closes its region: the reasoning background must stop before it, not
/// leave a shaded strip under the error message.
#[tokio::test]
async fn fatal_error_after_reasoning_leaves_the_gap_unshaded() {
    let (mut turn_coordinator, printer, out) = make_turn_coordinator_with_output();
    let mut retry_state = make_retry_state(3);
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    conv.update_events(|stream| {
        turn_coordinator.handle_event(stream, Event::reasoning(0, "Thinking.\n\n"));
    });

    let router = detached_router();
    let result = handle_stream_error(
        StreamError::other("auth failure"),
        &mut retry_state,
        &mut turn_coordinator,
        &conv,
        &printer,
        &router,
        &mut TurnInterrupts::none(),
    )
    .await;

    assert!(matches!(result, StreamErrorOutcome::Fatal(_)));

    printer.flush();
    assert_eq!(
        out.lock().clone(),
        "\u{1b}[48;5;236mThinking.\u{1b}[48;5;236m\u{1b}[K\u{1b}[0m\n\n"
    );
}

#[tokio::test]
async fn interrupt_during_backoff_cuts_wait_short() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    // A provider-specified retry delay far longer than the test timeout: the
    // only way this test finishes quickly is the interrupt cutting it short.
    let config = RequestConfig {
        max_retries: 3,
        base_backoff_ms: 1,
        max_backoff_secs: 120,
        stream_idle_timeout_secs: 120,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    };
    let mut retry_state = StreamRetryState::new(config);
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    let (router, signals) = test_router();
    let router = std::sync::Arc::new(router);
    // On the current-thread runtime this task first runs only after the test
    // task yields, and `handle_stream_error` has no await points before its
    // backoff select! — so the temporary backoff handler is registered before
    // this send can happen. The ordering is a scheduler guarantee, not a
    // wall-clock bet.
    let signal_handle = tokio::spawn(async move {
        signals.interrupt().await;
    });

    let error = StreamError::rate_limit(Some(Duration::from_mins(1)));
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        handle_stream_error(
            error,
            &mut retry_state,
            &mut turn_coordinator,
            &conv,
            &printer,
            &router,
            &mut TurnInterrupts::none(),
        ),
    )
    .await
    .expect("the interrupt must cut the 60s backoff short");

    signal_handle.await.unwrap();

    assert!(matches!(result, StreamErrorOutcome::Interrupted(_)));
    // The attempt was recorded before the wait began.
    assert_eq!(retry_state.consecutive_failures, 1);
}

fn make_long_backoff_retry_state() -> StreamRetryState {
    StreamRetryState::new(RequestConfig {
        max_retries: 3,
        base_backoff_ms: 1,
        max_backoff_secs: 120,
        stream_idle_timeout_secs: 120,
        max_response_bytes: MaxResponseBytes::default(),
        cache: CachePolicy::default(),
    })
}

#[tokio::test]
async fn client_stop_during_backoff_cuts_wait_short() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_long_backoff_retry_state();
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
    });

    let (sender, mut interrupts) = TurnInterrupts::channel();
    // On the current-thread runtime, the spawned task runs once
    // `handle_stream_error` yields at the backoff `select!`.
    let send = tokio::spawn(async move {
        let delivery = sender.try_send(InterruptAction::Stop).unwrap();
        delivery.await
    });

    let router = detached_router();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        handle_stream_error(
            StreamError::rate_limit(Some(Duration::from_mins(1))),
            &mut retry_state,
            &mut turn_coordinator,
            &conv,
            &printer,
            &router,
            &mut interrupts,
        ),
    )
    .await
    .expect("the stop must cut the 60s backoff short");

    assert!(
        matches!(
            result,
            StreamErrorOutcome::ClientInterrupt(InterruptAction::Stop)
        ),
        "{result:?}"
    );
    send.await
        .unwrap()
        .expect("the stop was taken, so its sender is told");
    assert_eq!(retry_state.consecutive_failures, 1);
}

// By the time backoff starts, `handle_stream_error` has already committed the
// partial response and reset the coordinator, so `apply_streaming_interrupt`
// must append the reply once after the partial response without duplicating it.
#[tokio::test]
async fn client_reply_during_backoff_follows_the_committed_partial_response() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut retry_state = make_long_backoff_retry_state();
    let mut turn_coordinator = make_turn_coordinator();
    let (_ws, lock) = make_test_lock();
    let conv = lock.as_mut();
    conv.update_events(|stream| {
        turn_coordinator.start_turn(stream, ChatRequest::from("test"));
        turn_coordinator.handle_event(stream, Event::message(0, "Hello world"));
    });

    let (sender, mut interrupts) = TurnInterrupts::channel();
    let delivery = sender
        .try_send(InterruptAction::Reply {
            content: "Try again.".into(),
            echo: false,
        })
        .unwrap();

    let router = detached_router();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        handle_stream_error(
            StreamError::rate_limit(Some(Duration::from_mins(1))),
            &mut retry_state,
            &mut turn_coordinator,
            &conv,
            &printer,
            &router,
            &mut interrupts,
        ),
    )
    .await
    .expect("the reply must cut the 60s backoff short");
    delivery.await.expect("the reply was taken");

    let StreamErrorOutcome::ClientInterrupt(action) = result else {
        panic!("expected a client interrupt, got {result:?}");
    };
    let applied = conv
        .update_events(|stream| apply_streaming_interrupt(action, &mut turn_coordinator, stream));

    assert_eq!(applied, StreamingInterruptResult::Break);
    assert_eq!(turn_coordinator.current_phase(), TurnPhase::Streaming);

    let tail: Vec<_> = conv
        .events()
        .iter()
        .filter_map(|event| {
            if let Some(ChatResponse::Message { message }) = event.as_chat_response() {
                Some(format!("response: {message}"))
            } else {
                event
                    .as_chat_request()
                    .map(|request| format!("request: {}", request.content))
            }
        })
        .collect();
    assert_eq!(tail, [
        "request: test",
        "response: Hello world",
        "request: Try again.",
    ]);
}
