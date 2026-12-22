#![expect(
    clippy::unused_async_trait_impl,
    reason = "test doubles implement async traits synchronously"
)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use futures::stream;
use jp_config::{
    assistant::tool_choice::ToolChoice,
    model::id::{ModelIdConfig, Name, ProviderId},
};
use jp_conversation::{ConversationStream, thread::Thread};

use super::*;
use crate::{
    error::{Error, StreamError, StreamErrorKind},
    event::{Event, FinishReason, NoticeSink},
    model::ModelDetails,
    provider::{Provider, mock::MockProvider},
    query::Truncation,
    stream::EventStream,
};

fn empty_query() -> ChatQuery {
    ChatQuery {
        thread: Thread {
            system_prompt: None,
            sections: vec![],
            events: ConversationStream::new_test(),
        },
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    }
}

fn model() -> ModelDetails {
    ModelDetails::empty(ModelIdConfig {
        provider: ProviderId::Test,
        name: "mock-model".parse().expect("valid model name"),
    })
}

/// Default base backoff for tests.
const TEST_BASE_BACKOFF_MS: u64 = 1000;

/// Default max backoff for tests.
const TEST_MAX_BACKOFF_SECS: u64 = 60;

struct ChangingCredential(AtomicUsize);

impl Provider for ChangingCredential {
    async fn model_details(&self, _: &Name) -> Result<ModelDetails> {
        Ok(model())
    }
    async fn models(&self) -> Result<Vec<ModelDetails>> {
        Ok(vec![model()])
    }
    async fn chat_completion_stream(&self, _: &ModelDetails, _: ChatQuery) -> Result<EventStream> {
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(Box::pin(stream::iter(vec![Err(
                StreamError::subscription_exhausted("spent", None, None).with_credential_change(),
            )]))),
            1 => Ok(Box::pin(stream::iter(vec![
                Ok(Event::message(0, "second account")),
                Ok(Event::Finished(FinishReason::Completed)),
            ]))),
            _ => panic!("unexpected extra request"),
        }
    }
}

#[tokio::test]
async fn collected_requests_follow_credential_changes_without_transient_retries() {
    let provider = ChangingCredential(AtomicUsize::new(0));
    let config = RetryConfig {
        max_retries: 0,
        ..RetryConfig::default()
    };
    let sink = NoticeSink::new(|_| {});
    let events = collect_with_retry(&provider, &model(), empty_query(), &config, &sink)
        .await
        .unwrap();
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
    assert_eq!(events, vec![
        Event::message(0, "second account"),
        Event::Finished(FinishReason::Completed)
    ]);
}

/// Rejects its first `rejections` responses after streaming part of them.
struct RejectingProvider {
    rejections: usize,
    requests: AtomicUsize,
}

impl Provider for RejectingProvider {
    async fn model_details(&self, _: &Name) -> Result<ModelDetails> {
        Ok(model())
    }
    async fn models(&self) -> Result<Vec<ModelDetails>> {
        Ok(vec![model()])
    }
    async fn chat_completion_stream(&self, _: &ModelDetails, _: ChatQuery) -> Result<EventStream> {
        let request = self.requests.fetch_add(1, Ordering::SeqCst);
        let events = if request < self.rejections {
            vec![
                Ok(Event::message(0, "rejected")),
                Err(StreamError::unusable_response("schema not matched")),
            ]
        } else {
            vec![
                Ok(Event::message(0, "accepted")),
                Ok(Event::Finished(FinishReason::Completed)),
            ]
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

/// Collect from a [`RejectingProvider`], returning the result and the number of
/// requests sent.
async fn collect_rejected(rejections: usize, max_retries: u32) -> (Result<Vec<Event>>, usize) {
    let provider = RejectingProvider {
        rejections,
        requests: AtomicUsize::new(0),
    };
    let config = RetryConfig {
        max_retries,
        ..RetryConfig::default()
    };
    let sink = NoticeSink::new(|_| {});
    let result = collect_with_retry(&provider, &model(), empty_query(), &config, &sink).await;
    (result, provider.requests.load(Ordering::SeqCst))
}

#[tokio::test]
async fn collect_with_retry_replaces_an_unusable_response() {
    let (result, requests) = collect_rejected(1, 3).await;

    assert_eq!(result.unwrap(), vec![
        Event::message(0, "accepted"),
        Event::Finished(FinishReason::Completed),
    ]);
    assert_eq!(requests, 2);
}

#[tokio::test]
async fn collect_with_retry_resends_after_an_unusable_response_only_once() {
    let (result, requests) = collect_rejected(2, 3).await;

    assert!(
        matches!(
            &result,
            Err(Error::Stream(error))
                if error.kind == StreamErrorKind::UnusableResponse { retryable: true }
        ),
        "{result:?}"
    );
    assert_eq!(requests, 2);
}

#[tokio::test]
async fn collect_with_retry_does_not_resend_when_the_provider_gave_up() {
    let kind = StreamErrorKind::UnusableResponse { retryable: false };
    let (provider, requests) =
        MockProvider::with_stream_error(kind, "no structured result").capturing_requests();
    let sink = NoticeSink::new(|_| {});

    let result = collect_with_retry(
        &provider,
        &model(),
        empty_query(),
        &RetryConfig::default(),
        &sink,
    )
    .await;

    assert!(result.is_err());
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn collect_with_retry_does_not_resend_when_retries_are_disabled() {
    let (result, requests) = collect_rejected(1, 0).await;

    assert!(result.is_err());
    assert_eq!(requests, 1);
}

#[test]
fn backoff_increases() {
    let d1 = exponential_backoff(1, TEST_BASE_BACKOFF_MS, TEST_MAX_BACKOFF_SECS);
    let d2 = exponential_backoff(2, TEST_BASE_BACKOFF_MS, TEST_MAX_BACKOFF_SECS);
    let d3 = exponential_backoff(3, TEST_BASE_BACKOFF_MS, TEST_MAX_BACKOFF_SECS);

    // Base delays should roughly double
    // attempt 1: ~1000ms, attempt 2: ~2000ms, attempt 3: ~4000ms
    assert!(d1 < d2);
    assert!(d2 < d3);
}

#[test]
fn backoff_capped() {
    let d_high = exponential_backoff(100, TEST_BASE_BACKOFF_MS, TEST_MAX_BACKOFF_SECS);

    assert_eq!(d_high, Duration::from_secs(TEST_MAX_BACKOFF_SECS));
}

#[test]
fn backoff_respects_config() {
    // Custom base and max
    let d1 = exponential_backoff(1, 500, 10);
    let d2 = exponential_backoff(1, 2000, 10);

    // Higher base should give higher delay
    assert!(d1 < d2);

    // Should respect max cap
    let d_capped = exponential_backoff(100, 1000, 5);
    assert_eq!(d_capped, Duration::from_secs(5));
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

/// A provider delay below the cap is passed through untouched, and jitter is
/// only ever added to it, never subtracted.
#[test]
fn retry_delay_only_ever_adds_to_a_provider_delay() {
    for _ in 0..200 {
        let delay = retry_delay(
            Some(Duration::from_secs(30)),
            1,
            TEST_BASE_BACKOFF_MS,
            TEST_MAX_BACKOFF_SECS,
        );

        assert_within_jitter_window(delay, Duration::from_secs(30));
    }
}

/// Cerebras answers a rate limit with `retry-after: 60`, so several sessions
/// sharing one API key are handed the identical delay at the same moment.
/// Here it is above the cap, which pins every one of them to the same ceiling:
/// the case where jitter folded inside the bound would vanish and they would
/// all resume in the same instant, triggering the limit again.
///
/// Asserting only the window would pass if jitter never fired at all, so this
/// also pins that repeated calls actually differ.
#[test]
fn retry_delay_spreads_concurrent_sessions_at_the_ceiling() {
    let delays: Vec<_> = (0..200)
        .map(|_| retry_delay(Some(Duration::from_mins(1)), 1, TEST_BASE_BACKOFF_MS, 30))
        .collect();

    let distinct: std::collections::BTreeSet<_> = delays.iter().collect();
    assert!(
        distinct.len() > 100,
        "200 delays produced only {} distinct values; they resume together",
        distinct.len()
    );
}

/// `max_backoff_secs` wins over a longer `retry_after`, so a provider asking
/// for ten minutes against a one-minute cap is waited out in about a minute.
#[test]
fn retry_delay_bounds_a_long_provider_delay() {
    let delay = retry_delay(Some(Duration::from_mins(10)), 1, TEST_BASE_BACKOFF_MS, 60);

    assert_within_jitter_window(delay, Duration::from_mins(1));
}

/// Without provider guidance the delay grows exponentially, and each attempt
/// stays inside its own window.
#[test]
fn retry_delay_falls_back_to_exponential_backoff() {
    for (attempt, base_ms) in [(1, 1000), (2, 2000), (3, 4000)] {
        let delay = retry_delay(None, attempt, TEST_BASE_BACKOFF_MS, TEST_MAX_BACKOFF_SECS);

        assert_within_jitter_window(delay, Duration::from_millis(base_ms));
    }
}

/// A delay too short to carve a jitter window out of is returned unchanged.
/// The naive implementation asks for a random value in `0..0`, which panics.
#[test]
fn retry_delay_leaves_a_sub_millisecond_window_alone() {
    let delay = retry_delay(Some(Duration::from_millis(3)), 1, 1, 60);

    assert_eq!(delay, Duration::from_millis(3));
}

#[test]
fn stream_error_is_retryable() {
    // Retryable error kinds
    assert!(StreamError::timeout("test").is_retryable());
    assert!(StreamError::connect("test").is_retryable());
    assert!(StreamError::rate_limit(None).is_retryable());
    assert!(StreamError::transient("test").is_retryable());
    assert!(StreamError::unusable_response("test").is_retryable());

    // Non-retryable
    assert!(!StreamError::other("test").is_retryable());
}

/// A sink that records every notice it is handed.
fn recording_sink() -> (NoticeSink, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(vec![]));
    let sink = NoticeSink::new({
        let seen = Arc::clone(&seen);
        move |notice| seen.lock().unwrap().push(notice.to_owned())
    });

    (sink, seen)
}

/// A notice reported by an attempt that then failed still reaches the sink.
///
/// The switch onto per-token billing that a notice announces already happened;
/// discarding it with the rest of the failed attempt would leave the only
/// record of it in the attempt nobody sees.
#[tokio::test]
async fn collect_with_retry_delivers_notices_from_an_attempt_that_failed() {
    let provider = MockProvider::with_batches(vec![
        // Reports a credential switch, then dies in a way worth retrying.
        vec![
            Event::Notice("subscription limit reached (personal)".to_owned()),
            Event::message(0, "partial"),
        ],
        vec![
            Event::Notice("continuing with api_key".to_owned()),
            Event::message(0, "done"),
            Event::Finished(FinishReason::Completed),
        ],
    ]);

    let config = RetryConfig {
        max_retries: 2,
        base_backoff_ms: 1,
        max_backoff_secs: 1,
        max_response_bytes: None,
    };

    let (sink, seen) = recording_sink();
    let events = collect_with_retry(&provider, &model(), empty_query(), &config, &sink)
        .await
        .expect("the second attempt completes");

    assert_eq!(*seen.lock().unwrap(), [
        "subscription limit reached (personal)",
        "continuing with api_key",
    ]);

    // The failed attempt's content is discarded, and the notices went to the
    // sink rather than into the events.
    assert_eq!(events, [
        Event::ResponseStart,
        Event::message(0, "done"),
        Event::Finished(FinishReason::Completed),
    ]);
}

/// A request that fails outright still reports what it did on the way.
///
/// The notice is the only record that the request ran on a credential the user
/// did not expect; an error in its place would say nothing about the billing.
#[tokio::test]
async fn collect_with_retry_delivers_notices_when_the_request_fails() {
    let provider = MockProvider::with_batches(vec![vec![
        Event::Notice("subscription limit reached (personal)".to_owned()),
        Event::message(0, "partial"),
    ]]);

    let config = RetryConfig {
        max_retries: 0,
        base_backoff_ms: 1,
        max_backoff_secs: 1,
        max_response_bytes: None,
    };

    let (sink, seen) = recording_sink();
    collect_with_retry(&provider, &model(), empty_query(), &config, &sink)
        .await
        .expect_err("a stream without a terminal event fails");

    assert_eq!(*seen.lock().unwrap(), [
        "subscription limit reached (personal)"
    ]);
}

#[tokio::test]
async fn collect_with_retry_applies_the_output_ceiling_without_retrying() {
    // One scripted request is deliberate. If OutputLimit is misclassified as
    // retryable, the mock panics when collect_with_retry asks for a second one.
    let provider = MockProvider::with_batches(vec![vec![
        Event::message(0, "0123456789"),
        Event::message(0, "0123456789"),
        Event::message(0, "0123456789"),
    ]]);
    let config = RetryConfig {
        max_retries: 5,
        base_backoff_ms: 1,
        max_backoff_secs: 1,
        max_response_bytes: Some(25),
    };

    let (sink, _) = recording_sink();
    let error = collect_with_retry(&provider, &model(), empty_query(), &config, &sink)
        .await
        .expect_err("response must stop at the configured ceiling");

    assert!(
        matches!(
            error,
            Error::Stream(StreamError {
                kind: StreamErrorKind::OutputLimit,
                ..
            })
        ),
        "got: {error:?}"
    );
}

#[test]
fn stream_error_with_retry_after() {
    let err = StreamError::rate_limit(Some(Duration::from_secs(30)));
    assert_eq!(err.retry_after, Some(Duration::from_secs(30)));
    assert!(err.is_retryable());
}
