use std::{
    error::Error as _,
    fmt,
    sync::{Arc, Mutex},
};

use serde_json::json;
use tracing::{
    Event as TracingEvent, Level, Subscriber,
    field::{Field, Visit},
    subscriber::with_default,
};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt as _},
    registry,
};

use super::*;
use crate::error::StreamErrorKind;

/// Accepts both the display name reported in session updates (`"Claude Ultra"`)
/// and the short name used by the CLI auth probe (`"ultra"`).
#[test]
fn ultra_is_a_subscription_plan() {
    for plan in ["Claude Ultra", "ultra"] {
        let auth: AgentAuth = serde_json::from_value(json!({
            "kind": "account",
            "label": "Claude Ultra",
            "account": {"plan": plan},
        }))
        .unwrap();
        assert!(auth.is_subscription(), "{plan}");
    }
}

/// Test-only observer of the SDK-message diagnostic this module emits.
#[derive(Clone, Default)]
struct FrameCapture(Arc<Mutex<Vec<String>>>);

impl FrameCapture {
    fn frames(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

struct FrameVisitor(Option<String>);

impl Visit for FrameVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "sdk" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn fmt::Debug) {}
}

impl<S: Subscriber> Layer<S> for FrameCapture {
    fn on_event(&self, event: &TracingEvent<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "jp_llm::provider::anthropic::acp::protocol" {
            return;
        }
        let mut visitor = FrameVisitor(None);
        event.record(&mut visitor);
        if let Some(frame) = visitor.0 {
            self.0.lock().unwrap().push(frame);
        }
    }
}

#[test]
fn subscription_quota_notification_preserves_scope_and_reset() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day_sonnet","resetsAt":1_783_080_000}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::SubscriptionExhausted);
    assert_eq!(error.quota_scope.as_deref(), Some("seven_day_sonnet"));
    assert_eq!(error.quota_reset.unwrap().timestamp(), 1_783_080_000);
    assert_eq!(error.message(), "Claude Code subscription limit reached");
    assert!(!error.is_retryable());
}

// Any model family can have its own window; the scope keeps the cooldown to
// that family.
#[test]
fn a_family_window_rejection_is_scoped_to_that_family() {
    for scope in ["seven_day_fable", "five_hour_fable", "seven_day_haiku"] {
        let mut state = state();
        let error = state
            .sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":scope,"resetsAt":1_783_080_000}})))
            .unwrap_err();

        assert_eq!(
            error.kind,
            StreamErrorKind::SubscriptionExhausted,
            "{scope}"
        );
        assert_eq!(error.quota_scope.as_deref(), Some(scope));
    }
}

// A Fable limit reached mid-prompt arrives as an assistant error followed by
// the rejected usage window that triggers a credential switch.
#[test]
fn a_fable_limit_reached_while_prompting_exhausts_the_family() {
    let mut state = state();
    assert_eq!(state.sdk(notification(json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":"You've reached your Fable limit. Switch to another model, or manage usage credits to continue."}]}}))).unwrap(), vec![]);

    let error = state
        .sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day_fable","resetsAt":1_783_080_000}})))
        .unwrap_err();

    assert_eq!(error.kind, StreamErrorKind::SubscriptionExhausted);
    assert_eq!(error.quota_scope.as_deref(), Some("seven_day_fable"));
    assert_eq!(error.quota_reset.unwrap().timestamp(), 1_783_080_000);
}

// An `overage` rejection without `credits_required` names no usage window and no
// exhausted allowance, so it does not switch credentials.
#[test]
fn a_rejection_outside_a_usage_window_does_not_exhaust_the_subscription() {
    let mut state = state();

    let events = state
        .sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"overage"}})))
        .unwrap();

    assert_eq!(events, vec![]);
}

/// Captures `(level, message)` pairs from this module's tracing events.
#[derive(Clone, Default)]
struct MessageCapture(Arc<Mutex<Vec<(Level, String)>>>);

struct MessageVisitor(String);

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl<S: Subscriber> Layer<S> for MessageCapture {
    fn on_event(&self, event: &TracingEvent<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "jp_llm::provider::anthropic::acp::protocol" {
            return;
        }
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.0));
    }
}

// JP's trace log keeps this module's debug events and drops its trace events,
// which carry whole SDK messages.
#[test]
fn rate_limit_diagnostics_are_logged_at_debug() {
    let capture = MessageCapture::default();
    let subscriber = registry().with(capture.clone());
    with_default(subscriber, || {
        let mut state = state();
        state.sdk(notification(json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":"You've reached your Fable limit."}]}}))).unwrap();
        state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day_fable"}}))).unwrap_err();
    });

    let diagnostics = capture
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(level, _)| *level != Level::TRACE)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(diagnostics, vec![
        (
            Level::DEBUG,
            "Claude Code reported a rate limit; waiting for its usage window".to_owned()
        ),
        (Level::DEBUG, "Claude Code rate limit event".to_owned()),
    ]);
}

#[test]
fn credits_required_is_subscription_exhaustion_without_a_window() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","errorCode":"credits_required"}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::SubscriptionExhausted);
    assert_eq!(error.quota_scope, None);
    assert_eq!(error.quota_reset, None);
}

#[test]
fn warning_and_rejected_overage_do_not_exhaust_the_subscription() {
    let mut state = state();
    assert_eq!(state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","overageStatus":"rejected"}}))).unwrap(), vec![]);
    assert_eq!(state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","overageStatus":"rejected"}}))).unwrap(), vec![]);
    assert_eq!(
        state
            .sdk(notification(
                json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}})
            ))
            .unwrap(),
        vec![]
    );
}

#[test]
fn rate_limit_details_can_arrive_after_the_assistant_error() {
    let mut state = state();
    assert_eq!(state.sdk(notification(json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":"Rate limited."}]}}))).unwrap(), vec![]);
    let error = state.sdk(notification(json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour"}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::SubscriptionExhausted);
}

#[test]
fn oversized_prompt_uses_the_context_window_error_kind() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"assistant","error":"invalid_request","message":{"content":[{"type":"text","text":"Prompt is too long"}]}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::ContextWindowExceeded);
    assert!(!error.is_retryable());
    assert_eq!(
        error.message(),
        "Claude Code rejected the request for model `claude-opus-5`: Prompt is too long"
    );
    let source = error.source().unwrap().downcast_ref::<Error>().unwrap();
    assert!(
        matches!(source, Error::RequestRejected { model, detail } if model.as_ref() == "claude-opus-5" && detail == "Prompt is too long")
    );
}

#[test]
fn unrelated_invalid_requests_are_not_context_window_errors() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"assistant","error":"invalid_request","message":{"content":[{"type":"text","text":"Unsupported thinking configuration"}]}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Other);
    assert_eq!(
        error.message(),
        "Claude Code rejected the request for model `claude-opus-5`: Unsupported thinking \
         configuration"
    );
}

fn state() -> State {
    let mut state = State::new(
        "claude-opus-5".parse().unwrap(),
        ["lookup".into()].into_iter(),
        false,
    );
    state.session = Some("session-fixed".into());
    state.authenticated = true;
    state.live = true;
    state
        .sdk(notification(
            json!({"type":"system","subtype":"init","tools":["mcp__jp__lookup"]}),
        ))
        .unwrap();
    state
}

fn notification(message: Value) -> SdkNotification {
    SdkNotification {
        session_id: "session-fixed".into(),
        message: serde_json::from_value(message).unwrap(),
    }
}

fn permission() -> RequestPermissionRequest {
    serde_json::from_value(json!({
        "sessionId":"session-fixed",
        "toolCall":{"toolCallId":"tool-fixed","rawInput":{"path":"README.md"},"_meta":{"claudeCode":{"toolName":"mcp__jp__lookup"}}},
        "options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]
    })).unwrap()
}

#[test]
fn dispatch_uses_permission_identity_and_original_arguments() {
    let mut state = state();
    let (response, events) = state.permission(permission()).unwrap();
    assert_eq!(
        serde_json::to_value(response).unwrap(),
        json!({"outcome":{"outcome":"selected","optionId":"once"}})
    );
    assert_eq!(events, vec![
        Event::Part {
            index: 0,
            part: EventPart::ToolCall(ToolCallPart::Start {
                id: "tool-fixed".into(),
                name: "lookup".into(),
                decoding: None
            }),
            metadata: Map::new()
        },
        Event::Part {
            index: 0,
            part: EventPart::ToolCall(ToolCallPart::ArgumentChunk(
                r#"{"path":"README.md"}"#.into()
            )),
            metadata: Map::new()
        },
        Event::flush(0),
        Event::Finished(FinishReason::Completed)
    ]);
    let error = state.permission(permission()).unwrap_err();
    assert_eq!(
        error.message(),
        "ACP repeated a dispatched tool-call identifier"
    );
}

#[test]
fn tool_only_response_records_usage_without_counting_replay_or_subagents() {
    let mut state = state();
    state.live = false;
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-replay","model":"claude-opus-5","usage":{"input_tokens":999,"output_tokens":999}}}))).unwrap();
    state.live = true;
    state.sdk(notification(json!({"type":"assistant","parent_tool_use_id":"parent","message":{"id":"msg-child","model":"claude-haiku-4-5","usage":{"input_tokens":99,"output_tokens":99}}}))).unwrap();
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-tool","model":"claude-opus-5","content":[{"type":"tool_use","id":"tool-fixed","name":"mcp__jp__lookup","input":{"path":"README.md"}}],"usage":{"input_tokens":2,"output_tokens":9}}}))).unwrap();
    let (_, events) = state.permission(permission()).unwrap();
    let Event::Flush { metadata, .. } = &events[2] else {
        panic!("expected tool flush")
    };
    assert!(metadata.is_empty());
    assert_eq!(
        state.usage_snapshot(),
        json!({"native_session_id":"session-fixed","requests":{"msg-tool":{"model":"claude-opus-5","input_tokens":2,"output_tokens":9}}})
    );
}

#[test]
fn permission_uses_the_name_from_the_prior_tool_observation() {
    let mut state = state();
    state.observe(serde_json::from_value(json!({"sessionId":"session-fixed","update":{"sessionUpdate":"tool_call","toolCallId":"tool-fixed","title":"Lookup","_meta":{"claudeCode":{"toolName":"mcp__jp__lookup"}}}})).unwrap());
    let mut request = permission();
    request.tool_call.meta = None;
    let (_, events) = state.permission(request).unwrap();
    assert_eq!(events[0], Event::Part {
        index: 0,
        part: EventPart::ToolCall(ToolCallPart::Start {
            id: "tool-fixed".into(),
            name: "lookup".into(),
            decoding: None
        }),
        metadata: Map::new()
    });
}

#[test]
fn load_replay_does_not_emit_or_authorize_work() {
    let mut state = state();
    state.live = false;
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"OLD"}}}))).unwrap();
    assert_eq!(events, vec![]);
    let error = state.permission(permission()).unwrap_err();
    assert_eq!(
        error.message(),
        "ACP requested tool execution outside an authenticated live request"
    );
}

#[test]
fn unexpected_tools_fail_inventory_check() {
    let mut state = state();
    let error = state
        .sdk(notification(
            json!({"type":"system","subtype":"init","tools":["mcp__jp__lookup","Bash"]}),
        ))
        .unwrap_err();
    assert_eq!(
        error.message(),
        "Claude Code's actual tool inventory differs from JP's configured tools"
    );
}

#[test]
fn sdk_tool_observation_is_not_an_execution_request() {
    let mut state = state();
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool-fixed","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    assert_eq!(events, vec![Event::ToolCallPending {
        id: "tool-fixed".into(),
        name: "lookup".into()
    }]);
    assert!(state.has_tool_activity());
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}}))).unwrap();
    assert_eq!(events, vec![]);
    assert!(state.has_tool_activity());
    state
        .sdk(notification(
            json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}}),
        ))
        .unwrap();
    assert!(!state.has_tool_activity());
}

#[test]
fn a_late_sdk_start_cannot_restore_a_delegated_call_to_pending() {
    let mut state = state();
    state.permission(permission()).unwrap();
    state.sdk(notification(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-fixed","content":"done"}]}}))).unwrap();
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool-fixed","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    assert_eq!(events, vec![]);
}

/// Claude Code streams every model response of its tool loop in one ACP prompt,
/// so each response emits `ResponseStart` to reset per-response limits.
#[test]
fn each_model_response_starts_with_a_response_boundary() {
    let mut state = state();

    let first = state.sdk(message_start("msg-first", 8_002, 1_293)).unwrap();
    let second = state.sdk(message_start("msg-second", 9_295, 62)).unwrap();

    assert_eq!(first, vec![Event::ResponseStart]);
    assert_eq!(second, vec![Event::ResponseStart]);
}

#[test]
fn a_new_response_retracts_abandoned_pending_calls() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"abandoned","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"retry-response","model":"claude-opus-5","role":"assistant","content":[]}}}))).unwrap();
    assert_eq!(events, vec![
        Event::ToolCallPendingEnd {
            id: "abandoned".into()
        },
        Event::ResponseStart,
    ]);
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"replacement","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    assert_eq!(events, vec![Event::ToolCallPending {
        id: "replacement".into(),
        name: "lookup".into()
    }]);
}

#[test]
fn distinct_calls_to_the_same_tool_are_not_collapsed() {
    let mut state = state();
    let first = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool-fixed","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    let second = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"second","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    assert_eq!(first, vec![Event::ToolCallPending {
        id: "tool-fixed".into(),
        name: "lookup".into()
    }]);
    assert_eq!(second, vec![Event::ToolCallPending {
        id: "second".into(),
        name: "lookup".into()
    }]);
    let end = state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"tool_use"}}}))).unwrap();
    assert_eq!(end, vec![]);
    state.permission(permission()).unwrap();
    assert_eq!(state.retire_previews(), vec![Event::ToolCallPendingEnd {
        id: "second".into()
    }]);
}

#[test]
fn truncation_retracts_an_unfinished_tool_preview() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"truncated","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}}))).unwrap();
    assert_eq!(events, vec![Event::ToolCallPendingEnd {
        id: "truncated".into()
    }]);
    assert!(!state.has_tool_activity());
}

fn message_start(id: &str, read: u64, write: u64) -> SdkNotification {
    notification(
        json!({"type":"stream_event","event":{"type":"message_start","message":{"id":id,"model":"claude-opus-5","role":"assistant","content":[],"usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":read,"cache_creation_input_tokens":write}}}}),
    )
}

fn assistant(id: &str, read: u64, write: u64) -> SdkNotification {
    notification(
        json!({"type":"assistant","message":{"id":id,"model":"claude-opus-5","content":[],"usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":read,"cache_creation_input_tokens":write}}}),
    )
}

fn notices(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Notice(notice) => Some(notice.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_request_that_misses_the_previous_requests_cache_emits_a_notice() {
    let mut state = state();
    state.sdk(message_start("msg-first", 8_002, 1_293)).unwrap();
    // The full message repeats the request's usage; it is not a second request.
    let repeated = state.sdk(assistant("msg-first", 8_002, 1_293)).unwrap();

    let events = state
        .sdk(message_start("msg-second", 7_131, 2_164))
        .unwrap();

    assert_eq!(notices(&repeated), Vec::<&str>::new());
    assert_eq!(notices(&events), vec![
        "prompt cache not reused within the turn: read 7131 cached tokens, the previous request \
         cached 9295; please report this to JP"
    ]);
}

// Without partial stream events, the full assistant message is the first time a
// request is observed.
#[test]
fn a_miss_seen_only_in_the_full_message_emits_a_notice() {
    let mut state = state();
    state.sdk(assistant("msg-first", 8_002, 1_293)).unwrap();

    let events = state.sdk(assistant("msg-second", 100, 0)).unwrap();

    assert_eq!(notices(&events), vec![
        "prompt cache not reused within the turn: read 100 cached tokens, the previous request \
         cached 9295; please report this to JP"
    ]);
}

#[test]
fn a_request_that_reuses_the_previous_requests_cache_emits_no_notice() {
    let mut state = state();
    state.sdk(message_start("msg-first", 8_002, 1_293)).unwrap();

    let events = state.sdk(message_start("msg-second", 9_295, 62)).unwrap();

    assert_eq!(notices(&events), Vec::<&str>::new());
}

#[test]
fn final_usage_delta_wins_over_an_earlier_assistant_snapshot() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"msg-count","model":"claude-opus-5","role":"assistant","content":[],"usage":{"input_tokens":2,"output_tokens":1}}}}))).unwrap();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}}))).unwrap();
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-count","model":"claude-opus-5","usage":{"input_tokens":2,"output_tokens":1}}}))).unwrap();
    assert_eq!(
        state.usage_snapshot()["requests"]["msg-count"]["output_tokens"],
        7
    );
}

/// A `fallback` block means the requested model declined and the response is
/// being handed to a fallback model.
/// The request ends as a refusal and ignores any output from the fallback
/// model.
#[test]
fn refusal_fallback_ends_the_request_as_a_refusal() {
    let mut state = state();
    let fallback = json!({"type":"fallback","from":{"model":"claude-fable-5-2"},"to":{"model":"claude-opus-4-8"},"trigger":{"type":"refusal","category":"cyber"}});
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"msg-fallback","model":"claude-opus-4-8","role":"assistant","content":[]}}}))).unwrap();

    let start = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":fallback}}))).unwrap();
    assert_eq!(start, vec![Event::Finished(FinishReason::Refused {
        category: Some("cyber".into()),
        explanation: Some("the provider suggested claude-opus-4-8 instead".into()),
    })]);
    assert!(state.stopped);

    let answer = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Restart bztransmit."}}}))).unwrap();
    assert_eq!(answer, vec![]);
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-fallback","model":"claude-opus-4-8","content":[fallback,{"type":"text","text":"Restart bztransmit."}],"usage":{"input_tokens":2,"output_tokens":3}}}))).unwrap();
    state
        .sdk(notification(
            json!({"type":"result","subtype":"success","is_error":false}),
        ))
        .unwrap();
    assert_eq!(state.final_events, None);
}

#[test]
fn refusal_fallback_with_null_category_maps_to_none() {
    let mut state = state();
    let start = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"fallback","from":{"model":"claude-fable-5-2"},"to":{"model":"claude-opus-4-8"},"trigger":{"type":"refusal","category":null}}}}))).unwrap();
    assert_eq!(start, vec![Event::Finished(FinishReason::Refused {
        category: None,
        explanation: Some("the provider suggested claude-opus-4-8 instead".into()),
    })]);
}

/// A decline partway through the response retracts the declined model's
/// unfinished tool call before the refusal ends the request.
#[test]
fn refusal_fallback_retracts_a_pending_tool_call() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"declined-call","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    let start = state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"fallback","from":{"model":"claude-fable-5-2"},"to":{"model":"claude-opus-4-8"},"trigger":{"type":"refusal","category":"cyber"}}}}))).unwrap();
    assert_eq!(start, vec![
        Event::ToolCallPendingEnd {
            id: "declined-call".into()
        },
        Event::Finished(FinishReason::Refused {
            category: Some("cyber".into()),
            explanation: Some("the provider suggested claude-opus-4-8 instead".into()),
        }),
    ]);
}

#[test]
fn usage_does_not_delay_content_or_enter_event_metadata() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Answer."}}}))).unwrap();
    assert_eq!(
        state
            .sdk(notification(
                json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
            ))
            .unwrap(),
        vec![Event::flush(0)]
    );
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-fixed","model":"claude-opus-5","content":[{"type":"text","text":"Answer."}],"usage":{"input_tokens":2,"output_tokens":3,"cache_creation_input_tokens":0,"cache_read_input_tokens":500}}}))).unwrap();
    state.sdk(notification(json!({"type":"result","subtype":"success","is_error":false,"modelUsage":{"claude-opus-5":{"inputTokens":2,"outputTokens":3,"cacheReadInputTokens":500}},"total_cost_usd":0.01}))).unwrap();
    let events = state.final_events.take().unwrap();
    assert_eq!(events, vec![Event::Finished(FinishReason::Completed)]);
    assert_eq!(
        state.usage_snapshot(),
        json!({
            "native_session_id":"session-fixed",
            "requests":{"msg-fixed":{"model":"claude-opus-5","input_tokens":2,"output_tokens":3,"cache_creation_input_tokens":0,"cache_read_input_tokens":500}},
            "runtime":{"model_usage":{"claude-opus-5":{"inputTokens":2,"outputTokens":3,"cacheReadInputTokens":500}},"estimated_cost_usd":0.01}
        })
    );
}

#[test]
fn synthetic_error_reports_the_reason_not_a_model_mismatch() {
    let mut state = state();
    state.sdk(notification(json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":"Subscription allowance exhausted."}]}}))).unwrap();
    let error = state
        .sdk(notification(
            json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":[]}),
        ))
        .unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Other);
    assert_eq!(
        error.message(),
        "Claude Code rate_limit: Subscription allowance exhausted."
    );
}

/// Claude Code continues a turn after an API connection drop, so the
/// `server_error` message alone does not fail the request; if the turn ends in
/// an error result, the failure is reported as transient.
#[test]
fn lost_connection_the_runtime_gave_up_on_is_retryable() {
    let mut state = state();
    let report = state.sdk(notification(json!({"type":"assistant","error":"server_error","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: Your computer went to sleep mid-response. The response above may be incomplete."}]}})));
    assert_eq!(report.unwrap(), vec![]);

    let error = state
        .sdk(notification(
            json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":[]}),
        ))
        .unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Transient);
    assert_eq!(
        error.message(),
        "Claude Code server_error: API Error: Your computer went to sleep mid-response. The \
         response above may be incomplete."
    );
}

/// A subsequent assistant message clears a prior `server_error`, so a later
/// failure reports its own error rather than the earlier connection drop.
#[test]
fn recovered_connection_does_not_explain_a_later_failure() {
    let mut state = state();
    state.sdk(notification(json!({"type":"assistant","error":"server_error","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: Connection lost mid-response."}]}}))).unwrap();
    state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-fixed","model":"claude-opus-5","content":[{"type":"text","text":"Continuing."}],"usage":{"input_tokens":1,"output_tokens":1}}}))).unwrap();

    let error = state.sdk(notification(json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":["Adapter disconnected."]}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Other);
    assert_eq!(
        error.message(),
        "Claude Code request failed (error_during_execution): Adapter disconnected."
    );
}

/// Claude Code also reports mid-response server faults as `server_error` and
/// attempts to continue the turn, so an unrecovered server fault is reported as
/// transient just like a dropped connection.
#[test]
fn server_fault_the_runtime_gave_up_on_is_retryable() {
    let mut state = state();
    let report = state.sdk(notification(json!({"type":"assistant","error":"server_error","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: Server error mid-response. The response above may be incomplete."}]}})));
    assert_eq!(report.unwrap(), vec![]);

    let error = state
        .sdk(notification(
            json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":[]}),
        ))
        .unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Transient);
    assert_eq!(
        error.message(),
        "Claude Code server_error: API Error: Server error mid-response. The response above may \
         be incomplete."
    );
}

#[test]
fn runtime_can_resolve_a_model_alias() {
    let mut state = state();
    state.model = "claude-haiku-4-5".parse().unwrap();
    assert_eq!(state.sdk(notification(json!({"type":"assistant","message":{"id":"msg-haiku","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":1,"output_tokens":2}}}))).unwrap(), vec![]);
    assert_eq!(
        state.usage_snapshot()["requests"]["msg-haiku"]["model"],
        "claude-haiku-4-5-20251001"
    );
}

#[test]
fn unavailable_model_is_classified_with_the_requested_name() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"assistant","error":"model_not_found","message":{"content":[{"type":"text","text":"Not available on this account."}]}}))).unwrap_err();
    assert_eq!(
        error.message(),
        "Claude Code cannot use model `claude-opus-5`: Not available on this account."
    );
    assert_eq!(error.kind, StreamErrorKind::UnknownModel);
    assert!(!error.is_retryable());
}

#[test]
fn sdk_failure_preserves_the_reported_details() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":["Adapter disconnected."]}))).unwrap_err();
    assert_eq!(
        error.message(),
        "Claude Code request failed (error_during_execution): Adapter disconnected."
    );
}

#[test]
fn exhausted_runtime_output_limit_is_not_a_generic_or_retryable_error() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"assistant","error":"max_output_tokens","message":{"content":[{"type":"text","text":"Response exceeded 2048 output tokens."}]}}))).unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::MaxOutputTokens);
    assert!(!error.is_retryable());
}

/// Claude Code ends a turn whose structured output or strict tool call failed
/// its schema with the API's stop reason, whatever its `subtype`.
#[test]
fn schema_enforcement_failure_is_not_reported_as_completion() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"result","subtype":"success","is_error":true,"stop_reason":"schema_enforcement_failed"}))).unwrap_err();
    assert_eq!(
        error.message(),
        "The model's response did not match the requested output schema or a strict tool schema"
    );
    assert_eq!(error.kind, StreamErrorKind::UnusableResponse {
        retryable: true
    });
    assert_eq!(state.final_events, None);
}

/// Claude Code validates structured output through its `StructuredOutput` tool
/// and, after exhausting its own retries, ends the turn as a success with no
/// structured output.
#[test]
fn a_structured_turn_without_output_is_an_error() {
    let mut state = State::new("claude-opus-5".parse().unwrap(), std::iter::empty(), true);
    state.session = Some("session-fixed".into());
    state.authenticated = true;
    state.live = true;
    state
        .sdk(notification(
            json!({"type":"system","subtype":"init","tools":["StructuredOutput"]}),
        ))
        .unwrap();
    state.partial_messages_seen = true;

    let error = state.sdk(notification(json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","structured_output":null,"result":"I couldn't return this through `StructuredOutput`."}))).unwrap_err();

    assert_eq!(error.message(), "Claude Code returned no structured output");
    assert_eq!(error.kind, StreamErrorKind::UnusableResponse {
        retryable: false
    });
    assert_eq!(state.final_events, None);
}

/// A tool call still streaming when its schema check fails never finishes, so
/// its preview is retracted.
#[test]
fn schema_enforcement_failure_retracts_an_unfinished_tool_preview() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"unmatched","name":"mcp__jp__lookup","input":{}}}}))).unwrap();
    let events = state.sdk(notification(json!({"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"schema_enforcement_failed"}}}))).unwrap();
    assert_eq!(events, vec![Event::ToolCallPendingEnd {
        id: "unmatched".into()
    }]);
    assert!(!state.has_tool_activity());
}

#[test]
fn token_limit_is_not_reported_as_completion() {
    let mut state = state();
    state.sdk(notification(json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"max_tokens"}))).unwrap();
    assert_eq!(state.final_events.take().unwrap(), vec![Event::Finished(
        FinishReason::MaxTokens
    )]);
}

/// Every message, reasoning token and word of text JP renders on this route
/// arrives as a partial-message stream event; the complete assistant messages
/// are read for usage only.
/// Claude Code emits those events only when the adapter asks it to, and JP is
/// not the one asking.
///
/// A run that reaches its result without a single stream event has therefore
/// produced nothing to show, and reporting it as a completed turn would hand
/// the user an empty answer with no indication anything went wrong.
#[test]
fn a_turn_that_streamed_nothing_is_not_reported_as_completed() {
    let mut state = state();

    let error = state
        .sdk(notification(
            json!({"type":"result","subtype":"success","is_error":false}),
        ))
        .unwrap_err();

    assert_eq!(
        error.message(),
        "Claude Code streamed no partial messages; JP cannot read a response without them"
    );
}

#[test]
fn a_turn_that_streamed_is_reported_as_completed() {
    let mut state = state();
    state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Answer."}}}))).unwrap();

    state
        .sdk(notification(
            json!({"type":"result","subtype":"success","is_error":false}),
        ))
        .unwrap();

    assert_eq!(state.final_events.take().unwrap(), vec![Event::Finished(
        FinishReason::Completed
    )]);
}

/// The messages that decide how a turn ends -- the tool inventory, the result
/// and its stop reason, a rejected request -- never reach the stream-event
/// translator that traces content.
/// Tracing them at this dispatch point is what gives JP its own record of the
/// boundary, rather than depending on the JSON-RPC crate underneath to keep
/// logging frames.
#[test]
fn every_sdk_message_is_traced_at_the_boundary() {
    let capture = FrameCapture::default();
    let subscriber = registry().with(capture.clone());

    tracing::subscriber::with_default(subscriber, || {
        // `state()` opens with the `system`/`init` inventory message.
        let mut state = state();
        state.sdk(notification(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Answer."}}}))).unwrap();
        state
            .sdk(notification(
                json!({"type":"result","subtype":"success","is_error":false}),
            ))
            .unwrap();
    });

    let frames = capture.frames();
    assert_eq!(frames.len(), 3, "every message is traced once: {frames:?}");
    assert!(
        frames[0].contains(r#""subtype":"init""#),
        "got: {}",
        frames[0]
    );
    assert!(
        frames[1].contains(r#""type":"stream_event""#),
        "got: {}",
        frames[1]
    );
    assert!(
        frames[2].contains(r#""type":"result""#),
        "got: {}",
        frames[2]
    );
}

#[test]
fn persisted_tool_output_is_reported_instead_of_silently_accepted() {
    let mut state = state();
    let error = state.sdk(notification(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-fixed","content":"<persisted-output>\nOutput too large. Full output saved to: /tmp/result.txt\n</persisted-output>"}]}}))).unwrap_err();
    assert_eq!(
        error.message(),
        "Claude Code replaced tool result tool-fixed with a file reference; the ACP flow cannot \
         preserve this result inline"
    );
}

#[test]
fn successful_subtype_does_not_hide_refusal() {
    let mut state = state();
    state.sdk(notification(json!({"type":"result","subtype":"success","is_error":true,"stop_reason":"refusal","refusal":{"category":"test","explanation":"Refused fixture"}}))).unwrap();
    assert_eq!(state.final_events.take().unwrap(), vec![Event::Finished(
        FinishReason::Refused {
            category: Some("test".into()),
            explanation: Some("Refused fixture".into())
        }
    )]);
}
