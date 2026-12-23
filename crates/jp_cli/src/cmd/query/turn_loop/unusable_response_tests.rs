//! Turns where the provider rejects a response after streaming partial content.

#![expect(
    clippy::unused_async_trait_impl,
    reason = "test doubles implement async traits synchronously"
)]

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use camino::Utf8Path;
use camino_tempfile::tempdir;
use futures::stream;
use jp_config::{
    AppConfig,
    assistant::tool_choice::ToolChoice,
    model::id::{ModelIdConfig, Name, ProviderId},
};
use jp_conversation::{
    Conversation, EventKind,
    event::{ChatRequest, ChatResponse},
};
use jp_inquire::prompt::MockPromptBackend;
use jp_llm::{
    Error as LlmError, EventStream, StreamError, StreamErrorKind,
    event::{Event, FinishReason},
    model::ModelDetails,
    query::ChatQuery,
};
use jp_printer::{OutputFormat, Printer};
use jp_storage::backend::FsStorageBackend;
use jp_tool::InvocationContext;
use jp_workspace::Workspace;
use tokio::time::timeout;

use super::{
    PendingStreamTrim, ReplyDraft, ToolCoordinator, TurnInterrupts, empty_executor_source,
    run_turn_loop,
};
use crate::{error::Error, signals::tests::test_support::detached_router};

/// Answers each request with the next scripted response.
///
/// Panics on a request beyond the script, so a turn that resends more often
/// than expected fails instead of looping.
struct ScriptedProvider(Mutex<VecDeque<Vec<Result<Event, StreamError>>>>);

impl jp_llm::Provider for ScriptedProvider {
    async fn model_details(&self, name: &Name) -> Result<ModelDetails, LlmError> {
        Ok(ModelDetails::empty(ModelIdConfig {
            provider: ProviderId::Test,
            name: name.clone(),
        }))
    }

    async fn models(&self) -> Result<Vec<ModelDetails>, LlmError> {
        Ok(vec![])
    }

    async fn chat_completion_stream(
        &self,
        _model: &ModelDetails,
        _query: ChatQuery,
    ) -> Result<EventStream, LlmError> {
        let response = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("more requests than scripted responses");
        Ok(Box::pin(stream::iter(response)))
    }
}

/// A response that streams reasoning and a sentence before it is rejected.
fn rejected(text: &str) -> Vec<Result<Event, StreamError>> {
    vec![
        Ok(Event::reasoning(0, "Thinking.")),
        Ok(Event::flush(0)),
        Ok(Event::message(1, text)),
        Ok(Event::flush(1)),
        Err(StreamError::unusable_response("schema not matched")),
    ]
}

fn tool_call(id: &str) -> Vec<Result<Event, StreamError>> {
    vec![
        Ok(Event::tool_call_start(0, id, "missing")),
        Ok(Event::tool_call_args(0, "{}")),
        Ok(Event::flush(0)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]
}

fn answered(text: &str) -> Vec<Result<Event, StreamError>> {
    vec![
        Ok(Event::message(0, text)),
        Ok(Event::flush(0)),
        Ok(Event::Finished(FinishReason::Completed)),
    ]
}

struct TurnOutcome {
    result: Result<super::TurnEnding, Error>,

    /// Requests, responses, and tool events in the conversation, in order.
    events: Vec<String>,

    /// Persisted contents of the events file at the end of the turn.
    persisted: String,

    unused_responses: usize,
}

async fn run(responses: Vec<Vec<Result<Event, StreamError>>>) -> TurnOutcome {
    let tmp = tempdir().unwrap();
    let config = AppConfig::new_test();
    let fs = Arc::new(FsStorageBackend::new(&tmp.path().join(".jp")).unwrap());
    let mut workspace = Workspace::in_memory(tmp.path()).with_backend(fs.clone());
    let lock = workspace
        .create_and_lock_conversation(Conversation::default(), config.clone().into(), None)
        .unwrap();

    let provider = Arc::new(ScriptedProvider(Mutex::new(responses.into())));
    let model = ModelDetails::empty("test/scripted".parse().unwrap());
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let router = detached_router();

    let result = Box::pin(timeout(
        Duration::from_secs(10),
        run_turn_loop(
            provider.clone(),
            &model,
            &config,
            &router,
            Utf8Path::new("/tmp"),
            InvocationContext::default(),
            false,
            &lock,
            ToolChoice::Auto,
            &[],
            Arc::new(printer),
            Arc::new(MockPromptBackend::new()),
            ToolCoordinator::new(config.conversation.tools.clone(), empty_executor_source()),
            ChatRequest::from("question"),
            PendingStreamTrim::default(),
            router.turn_interrupt(),
            TurnInterrupts::none(),
            ReplyDraft::none(),
        ),
    ))
    .await
    .expect("the turn should end");

    let events = lock
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ChatRequest(request) => Some(format!("request: {}", request.content)),
            EventKind::ChatResponse(ChatResponse::Message { message }) => {
                Some(format!("message: {message}"))
            }
            EventKind::ChatResponse(_) => Some("other response".to_owned()),
            EventKind::ToolCallRequest(call) => Some(format!("call: {}", call.id)),
            EventKind::ToolCallResponse(response) => Some(format!("result: {}", response.id)),
            _ => None,
        })
        .collect();

    TurnOutcome {
        result,
        events,
        persisted: fs
            .read_test_events_raw(&lock.id())
            .expect("the events file should exist"),
        unused_responses: provider.0.lock().unwrap().len(),
    }
}

#[tokio::test]
async fn a_rejected_response_is_replaced_by_the_answer_to_the_resent_request() {
    let turn = run(vec![rejected("Rejected."), answered("Accepted.")]).await;

    turn.result.unwrap();
    assert_eq!(turn.events, ["request: question", "message: Accepted."]);
    assert_eq!(turn.unused_responses, 0);
}

/// Each attempt streams content before it is rejected, which resets the
/// transient retry budget.
/// The turn must still end after the second attempt, with an error.
#[tokio::test]
async fn a_second_rejection_fails_the_turn() {
    let turn = run(vec![
        rejected("First."),
        rejected("Second."),
        answered("Never requested."),
    ])
    .await;

    let Err(Error::Llm(LlmError::Stream(error))) = turn.result else {
        panic!("expected a stream error, got {:?}", turn.result);
    };
    assert_eq!(error.kind, StreamErrorKind::UnusableResponse {
        retryable: true
    });
    assert_eq!(turn.unused_responses, 1);
    assert_eq!(turn.events, ["request: question"]);
    assert!(turn.persisted.contains("chat_request"));
    assert!(!turn.persisted.contains("chat_response"));
}

/// The allowance belongs to a request, not to the turn, and earlier tool rounds
/// survive a later rejection.
#[tokio::test]
async fn every_request_in_a_turn_can_be_resent_once() {
    let turn = run(vec![
        rejected("First."),
        tool_call("call_1"),
        rejected("Second."),
        answered("Done."),
    ])
    .await;

    turn.result.unwrap();
    assert_eq!(turn.unused_responses, 0);
    assert_eq!(turn.events, [
        "request: question",
        "call: call_1",
        "result: call_1",
        "message: Done.",
    ]);
}
