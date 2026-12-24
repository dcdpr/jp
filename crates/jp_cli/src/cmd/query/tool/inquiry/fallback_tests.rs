//! Tests for inquiry fallback behavior when the inquiry model is unreachable.

use std::sync::atomic::{AtomicUsize, Ordering};

use jp_config::model::id::Name;
use jp_llm::{EventStream, error::StreamError, query::ChatQuery};

use super::*;

/// Mock provider whose requests always fail and whose `model_details` call
/// fails when `lookup_fails` is true.
#[derive(Default)]
struct UnreachableProvider {
    lookup_fails: bool,
    lookups: AtomicUsize,
    requests: AtomicUsize,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "test doubles implement async traits synchronously"
)]
impl jp_llm::Provider for UnreachableProvider {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails, jp_llm::Error> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        if self.lookup_fails {
            return Err(jp_llm::Error::MissingEnv("CHEAP_API_KEY".to_owned()));
        }
        Ok(ModelDetails::empty(ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, jp_llm::Error> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, jp_llm::Error> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Err(jp_llm::Error::MissingEnv("CHEAP_API_KEY".to_owned()))
    }
}

fn cheap_model() -> ModelIdConfig {
    "test/cheap".parse().unwrap()
}

fn unusable_provider() -> Result<Arc<dyn DynProvider>, SharedError> {
    Err(Arc::new(jp_llm::Error::MissingEnv(
        "CHEAP_API_KEY".to_owned(),
    )))
}

/// Build an [`LlmInquiryBackend`] using `model`, optionally falling back to a
/// main model with `temperature = 0.5` that answers `true`.
/// Returns the backend and captured fallback requests.
fn backend(
    model: InquiryModel,
    falls_back: bool,
) -> (LlmInquiryBackend, Arc<Mutex<Vec<ChatQuery>>>) {
    let (main, main_requests) = structured_provider(json!({ "answer": true })).capturing_requests();
    let mut settings = PartialModelConfig::default();
    settings.parameters.temperature = Some(0.5);
    let fallback = falls_back.then(|| {
        InquiryFallback::new(
            Arc::new(main),
            ModelDetails::empty("test/main".parse().unwrap()),
            settings,
        )
    });

    let config = InquiryConfig {
        model,
        ..test_inquiry_config(MockProvider::new(vec![]))
    };
    let backend = LlmInquiryBackend::new(config, IndexMap::new(), vec![], discard_notices())
        .with_fallback(fallback);

    (backend, main_requests)
}

async fn ask(backend: &LlmInquiryBackend, attempt: usize) -> Result<Value, InquiryError> {
    InquiryBackend::inquire(
        backend,
        test_events(),
        &tool_call_inquiry_id("call", "confirm", attempt),
        "test_tool",
        &test_question(),
        CancellationToken::new(),
    )
    .await
}

/// Inquiries whose provider failed to initialize fall back to the main model
/// with its settings.
#[tokio::test]
async fn an_unusable_provider_falls_back_to_the_main_model() {
    let model = InquiryModel::deferred(unusable_provider(), cheap_model());
    let (backend, main_requests) = backend(model, true);

    assert_eq!(ask(&backend, 1).await.unwrap(), json!(true));
    assert_eq!(ask(&backend, 2).await.unwrap(), json!(true));

    let requests = main_requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let config = requests[0].thread.events.config().unwrap();
    assert_eq!(config.assistant.model.parameters.temperature, Some(0.5));
}

/// Failed `model_details` lookups are cached for the turn so subsequent
/// inquiries fall back immediately.
#[tokio::test]
async fn a_failed_lookup_is_not_repeated() {
    let unreachable = Arc::new(UnreachableProvider {
        lookup_fails: true,
        ..UnreachableProvider::default()
    });
    let model = InquiryModel::deferred(Ok(unreachable.clone()), cheap_model());
    let (backend, main_requests) = backend(model, true);

    assert_eq!(ask(&backend, 1).await.unwrap(), json!(true));
    assert_eq!(ask(&backend, 2).await.unwrap(), json!(true));

    assert_eq!(unreachable.lookups.load(Ordering::SeqCst), 1);
    assert_eq!(main_requests.lock().unwrap().len(), 2);
}

/// Transient request errors are not cached, so the next inquiry retries the
/// inquiry model before falling back.
#[tokio::test]
async fn a_failed_request_falls_back_and_is_tried_again() {
    let unreachable = Arc::new(UnreachableProvider::default());
    let model = InquiryModel::deferred(Ok(unreachable.clone()), cheap_model());
    let (backend, main_requests) = backend(model, true);

    assert_eq!(ask(&backend, 1).await.unwrap(), json!(true));
    assert_eq!(ask(&backend, 2).await.unwrap(), json!(true));

    assert_eq!(unreachable.requests.load(Ordering::SeqCst), 2);
    assert_eq!(main_requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn without_a_fallback_the_inquiry_fails() {
    let model = InquiryModel::deferred(unusable_provider(), cheap_model());
    let (backend, main_requests) = backend(model, false);

    let error = ask(&backend, 1).await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "Inquiry model test/cheap is unusable: Missing environment variable: CHEAP_API_KEY"
    );
    assert_eq!(main_requests.lock().unwrap().len(), 0);
}

/// Responses truncated by `max_response_bytes` are not retried on the fallback
/// model.
#[tokio::test]
async fn response_exceeding_byte_limit_does_not_fall_back() {
    let runaway = MockProvider::new(vec![
        Event::structured(0, "0123456789".repeat(10)),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]);
    let (main, main_requests) = structured_provider(json!({ "answer": true })).capturing_requests();
    let fallback = InquiryFallback::new(
        Arc::new(main),
        ModelDetails::empty("test/main".parse().unwrap()),
        PartialModelConfig::default(),
    );
    let config = InquiryConfig {
        model: InquiryModel::known(Arc::new(runaway), ModelDetails::empty(cheap_model())),
        max_response_bytes: Some(10),
        ..test_inquiry_config(MockProvider::new(vec![]))
    };
    let backend = LlmInquiryBackend::new(config, IndexMap::new(), vec![], discard_notices())
        .with_fallback(Some(fallback));

    let error = ask(&backend, 1).await.unwrap_err();

    assert!(
        matches!(
            &error,
            InquiryError::Provider(jp_llm::Error::Stream(StreamError {
                kind: StreamErrorKind::OutputLimit,
                ..
            }))
        ),
        "got: {error:?}"
    );
    assert_eq!(main_requests.lock().unwrap().len(), 0);
}

/// When the provider rejects the inquiry model's response, the model was
/// reached, so the inquiry fails instead of falling back.
#[tokio::test]
async fn unusable_response_does_not_fall_back() {
    let kind = StreamErrorKind::UnusableResponse { retryable: true };
    let (rejecting, requests) =
        MockProvider::with_stream_error(kind, "schema not matched").capturing_requests();
    let model = InquiryModel::known(Arc::new(rejecting), ModelDetails::empty(cheap_model()));
    let (backend, main_requests) = backend(model, true);

    let error = ask(&backend, 1).await.unwrap_err();

    assert!(
        matches!(
            &error,
            InquiryError::Provider(jp_llm::Error::Stream(StreamError {
                kind: StreamErrorKind::UnusableResponse { .. },
                ..
            }))
        ),
        "got: {error:?}"
    );
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(main_requests.lock().unwrap().len(), 0);
}

/// Malformed structured answers are not retried on the fallback model.
#[tokio::test]
async fn malformed_answer_does_not_fall_back() {
    let model = InquiryModel::known(
        Arc::new(structured_provider(json!({ "unrelated": true }))),
        ModelDetails::empty(cheap_model()),
    );
    let (backend, main_requests) = backend(model, true);

    let error = ask(&backend, 1).await.unwrap_err();

    assert!(matches!(error, InquiryError::AnswerExtraction { .. }));
    assert_eq!(main_requests.lock().unwrap().len(), 0);
}
