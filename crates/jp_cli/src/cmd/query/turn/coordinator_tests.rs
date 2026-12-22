use jp_config::{
    AppConfig,
    style::reasoning::{ReasoningBackground, ReasoningDisplayConfig},
    types::color::Color,
};
use jp_conversation::{
    EventKind,
    event::{
        ChatResponse, InquiryQuestion, InquiryRequest, InquiryResponse, InquirySource,
        ToolCallRequest,
    },
};
use jp_llm::{event::FinishReason, event_builder::InvalidArguments};
use jp_printer::{OutputFormat, Printer};
use serde_json::{Map, Value, json};

use super::{super::state::TurnState, *};
use crate::cmd::query::interrupt::InterruptAction;

/// Strip ANSI escape codes for readable assertions on captured stdout.
fn strip_ansi(s: &str) -> String {
    let bytes = strip_ansi_escapes::strip(s);
    String::from_utf8(bytes).expect("valid utf-8 after stripping ANSI")
}

#[test]
fn pending_tool_progress_does_not_become_an_executable_or_partial_event() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );
    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    coordinator.handle_event(&mut stream, Event::ToolCallPending {
        id: "pending".into(),
        name: "fs_create_file".into(),
    });
    assert_eq!(coordinator.peek_partial_events(), [] as [ChatResponse; 0]);
    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);
    let result = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    assert!(matches!(result.action, Action::Done));
    assert_eq!(
        stream
            .iter()
            .filter_map(|event| event.as_tool_call_request())
            .count(),
        0
    );
}

#[test]
fn test_transitions_to_executing_on_tool_call() {
    let mut _turn_state = TurnState::default();
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);

    // Simulate tool call part
    let tool_call = ToolCallRequest {
        id: "call_1".into(),
        name: "tool".into(),
        arguments: serde_json::Map::new(),
    };

    coordinator.handle_event(
        &mut stream,
        Event::tool_call_start(0, tool_call.id.clone(), tool_call.name.clone()),
    );

    // Simulate flush
    coordinator.handle_event(&mut stream, Event::flush(0));

    // Simulate finished
    let action = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.current_phase(), TurnPhase::Executing);
    assert!(
        matches!(action.action, Action::ExecuteTools),
        "expected ExecuteTools, got {action:?}"
    );
    // The actual list of tool calls to execute is derived from the stream
    // (the durable source of truth), not carried in the Action.
    let tool_calls: Vec<_> = stream
        .iter()
        .filter_map(|e| e.as_tool_call_request())
        .collect();
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].id, "call_1");
}

/// Reasoning items split across several provider items form one region, so text
/// broken mid-word across the split renders as a single word.
///
/// Reproduces Anthropic's redaction shape: a thinking block is interrupted by
/// an opaque `redacted_thinking` block, which arrives as its own item holding
/// no text, and the thinking continues in the item after it.
/// Each item carries its own signature, so the three cannot be merged upstream
/// — the renderer has to treat them as one region.
#[test]
fn reasoning_items_split_by_a_redacted_item_render_as_one_region() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut style = AppConfig::new_test().style;
    style.reasoning.display = ReasoningDisplayConfig::Full;
    style.reasoning.background = ReasoningBackground::None;
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        style,
        None,
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("hello"));

    coordinator.handle_event(
        &mut stream,
        Event::reasoning(0, "I can test this directly by ver"),
    );
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(
        &mut stream,
        Event::reasoning(1, "").with_metadata_field("anthropic_redacted_thinking", "AAAA"),
    );
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::reasoning(2, "ifying the return value."));
    coordinator.handle_event(&mut stream, Event::flush(2));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    // Carrying the redacted payload is the only reason the content-less event
    // is kept, so pin the payload rather than the event count: the next request
    // has to replay it as a `redacted_thinking` block.
    let redacted: Vec<_> = stream
        .iter()
        .filter_map(|e| e.metadata.get("anthropic_redacted_thinking"))
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        redacted,
        ["AAAA"],
        "the redacted payload must survive into the stream"
    );

    printer.flush();
    let output = strip_ansi(&out.lock());
    assert!(
        output.ends_with("I can test this directly by verifying the return value.\n\n"),
        "reasoning items must form one region, got: {output:?}"
    );
}

/// A tool whose chrome is hidden puts nothing on screen, so the reasoning on
/// either side of it is one region and the gap between them keeps the reasoning
/// background.
///
/// The tool call ends the streaming cycle, and the cycle boundary is where the
/// renderer decides whether the region is over.
/// It is not: the turn still owes tool execution, and the same response
/// continues after it.
#[test]
fn a_hidden_tool_call_keeps_the_reasoning_region_continuous() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut style = AppConfig::new_test().style;
    style.reasoning.display = ReasoningDisplayConfig::Full;
    style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        style,
        None,
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("hello"));
    coordinator.handle_event(&mut stream, Event::reasoning(0, "First thought.\n\n"));
    coordinator.handle_event(&mut stream, Event::flush(0));

    // The turn loop owns the tool-call boundary and resolves it before the
    // call's events reach the coordinator. This tool's chrome is hidden.
    coordinator.enter_tool_call(false);
    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call-1", "lookup"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, "{}"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    coordinator.handle_tool_responses(&mut stream, vec![ToolCallResponse {
        id: "call-1".into(),
        result: Ok("done".into()),
    }]);

    coordinator.handle_event(&mut stream, Event::reasoning(0, "Second thought.\n\n"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    assert_eq!(
        out.lock().clone(),
        concat!(
            "\x1b[48;5;236mFirst thought.\x1b[48;5;236m\x1b[K\x1b[0m\n",
            // The gap across the hidden tool call: a shaded blank line rather
            // than the bare newline an ended region would leave.
            "\x1b[48;5;236m\x1b[K\x1b[49m\n",
            "\x1b[48;5;236mSecond thought.\x1b[48;5;236m\x1b[K\x1b[0m\n",
            "\n",
        )
    );
}

/// A provider response carrying two structured items produces two structured
/// events, and the second must not be appended inside the first's `json` fence.
///
/// Pins the live path: the chunks of item 0 carry no terminator, so the only
/// signal that its fence can close is its `Event::Flush`.
#[test]
fn consecutive_structured_events_render_as_separate_fences() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        Some("openai/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("extract"));

    coordinator.handle_event(&mut stream, Event::structured(0, r#"{"name":"Alice"}"#));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::structured(1, r#"{"name":"Bob"}"#));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let output = strip_ansi(&out.lock());
    assert_eq!(
        output.matches("```json").count(),
        2,
        "each structured item opens its own fence, got: {output:?}"
    );
}

/// The assistant header the view writes to stderr when a response starts.
const HEADER: &str =
    "\n── jp ──────────────────────────────────────────────────────────────────────────\n\n";

/// A model can stop cleanly after reasoning without writing an answer or
/// calling a tool.
/// The turn ends either way, so the user is told why nothing followed the
/// reasoning.
#[test]
fn completed_with_only_reasoning_prints_a_notice() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("plan it"));
    coordinator.handle_event(&mut stream, Event::reasoning(0, "Refining the plan."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    let outcome = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert!(matches!(outcome.action, Action::Done));
    printer.flush();
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}The model finished without responding.\n")
    );
}

/// Gemini's shape for an empty answer: reasoning, then a message holding only a
/// newline, then a clean stop.
/// A whitespace-only message commits nothing, so it is no answer either.
#[test]
fn completed_with_a_whitespace_only_message_prints_a_notice() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("plan it"));
    coordinator.handle_event(&mut stream, Event::reasoning(0, "Refining the plan."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::message(1, "\n"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}The model finished without responding.\n")
    );
}

#[test]
fn completed_with_a_message_prints_no_notice() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("plan it"));
    coordinator.handle_event(&mut stream, Event::reasoning(0, "Refining the plan."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::message(1, "Here is the plan."));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    assert_eq!(err.lock().as_str(), HEADER);
}

/// A provider can only report some things once a response completes, which is
/// while the last paragraph of that response is still buffered.
/// The paragraph is committed first, so the notice follows it.
#[test]
fn a_provider_notice_follows_the_paragraph_it_arrived_during() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("review it"));
    coordinator.handle_event(
        &mut stream,
        Event::message(0, "I did not repost those findings."),
    );
    coordinator.handle_event(
        &mut stream,
        Event::Notice("OpenAI dropped 11 reasoning items.".to_owned()),
    );

    // A single worker drains both stdout and stderr in queue order, so stdout
    // containing the paragraph confirms it was flushed before the notice.
    printer.flush();
    assert_eq!(out.lock().as_str(), "I did not repost those findings.\n\n");
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}WARN OpenAI dropped 11 reasoning items.\n")
    );
}

/// Nothing renders below a notice that closes the turn's last response, so the
/// blank line below it is written when that response finishes.
#[test]
fn a_provider_notice_ending_the_turn_is_followed_by_a_blank_line() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("review it"));
    coordinator.handle_event(&mut stream, Event::message(0, "All done."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(
        &mut stream,
        Event::Notice("OpenAI dropped 11 reasoning items.".to_owned()),
    );
    let outcome = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert!(matches!(outcome.action, Action::Done));
    printer.flush();
    assert_eq!(out.lock().as_str(), "All done.\n\n");
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}WARN OpenAI dropped 11 reasoning items.\n\n")
    );
}

/// A response that ends in tool calls is followed by their chrome, which brings
/// the blank line below the notice with it.
/// Writing one when the response finishes would leave two.
#[test]
fn a_provider_notice_ahead_of_tool_execution_leaves_the_gap_to_the_tools() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("look it up"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call-1", "lookup"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(
        &mut stream,
        Event::Notice("OpenAI dropped 11 reasoning items.".to_owned()),
    );
    let outcome = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert!(matches!(outcome.action, Action::ExecuteTools));
    printer.flush();
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}WARN OpenAI dropped 11 reasoning items.\n")
    );
}

/// A notice ahead of the response (a credential switch) sits under the
/// assistant header, with a blank line between it and the answer.
#[test]
fn a_provider_notice_is_set_apart_from_the_response_after_it() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("plan it"));
    coordinator.handle_event(
        &mut stream,
        Event::Notice("subscription limit reached (personal)".to_owned()),
    );
    coordinator.handle_event(&mut stream, Event::message(0, "Here is the plan."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}WARN subscription limit reached (personal)\n\n")
    );
    assert_eq!(out.lock().as_str(), "Here is the plan.\n\n");
}

/// Only the response to the latest request counts.
/// A tool call in the first cycle answers that cycle, and nothing after the
/// tool results answers the follow-up, so exactly one notice is printed: for
/// the follow-up.
#[test]
fn completed_follow_up_without_an_answer_prints_a_notice() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("look it up"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call-1", "lookup"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    // A tool call renders no assistant header, so nothing is on stderr yet.
    assert_eq!(err.lock().as_str(), "", "a tool call answers its cycle");

    coordinator.handle_tool_responses(&mut stream, vec![ToolCallResponse {
        id: "call-1".into(),
        result: Ok("done".into()),
    }]);
    coordinator.handle_event(&mut stream, Event::reasoning(0, "Thinking it over."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    assert_eq!(
        err.lock().as_str(),
        format!("{HEADER}The model finished without responding.\n")
    );
}

#[test]
fn finish_notice_silent_for_completed_and_retry() {
    assert!(finish_notice(&FinishReason::Completed, &[]).is_none());
    assert!(finish_notice(&FinishReason::Retry, &[]).is_none());
}

#[test]
fn finish_notice_max_tokens_plain() {
    let msg = finish_notice(&FinishReason::MaxTokens, &[]).expect("notice");
    assert!(msg.contains("max output tokens"));
    assert!(!msg.contains("tool call"));
}

#[test]
fn finish_notice_max_tokens_names_dropped_tool() {
    let dropped = vec!["fs_modify_file".to_string()];
    let msg = finish_notice(&FinishReason::MaxTokens, &dropped).expect("notice");
    assert!(msg.contains("fs_modify_file"));
    assert!(msg.contains("tool call"));
}

#[test]
fn finish_notice_other_uses_unquoted_string_detail() {
    let reason = FinishReason::Other(json!("content_filter"));
    let msg = finish_notice(&reason, &[]).expect("notice");
    assert!(msg.contains("content_filter"));
    assert!(
        !msg.contains('"'),
        "string detail should be unquoted: {msg}"
    );
}

#[test]
fn finish_notice_refused_renders_category_and_explanation() {
    let reason = FinishReason::Refused {
        category: Some("cyber".to_string()),
        explanation: Some("declined for safety".to_string()),
    };
    let msg = finish_notice(&reason, &[]).expect("notice");
    assert_eq!(
        msg,
        "The model declined this request (cyber): declined for safety. Reword the request, or \
         retry it on another model with `--model`."
    );
}

#[test]
fn finish_notice_refused_uncategorized() {
    let reason = FinishReason::Refused {
        category: None,
        explanation: None,
    };
    let msg = finish_notice(&reason, &[]).expect("notice");
    assert_eq!(
        msg,
        "The model declined this request. Reword the request, or retry it on another model with \
         `--model`."
    );
}

/// The provider's explanation is a complete sentence; the notice does not
/// duplicate its trailing period.
#[test]
fn finish_notice_refused_explanation_with_trailing_period() {
    let reason = FinishReason::Refused {
        category: Some("cyber".to_string()),
        explanation: Some("This request was declined.".to_string()),
    };
    let msg = finish_notice(&reason, &[]).expect("notice");
    assert_eq!(
        msg,
        "The model declined this request (cyber): This request was declined. Reword the request, \
         or retry it on another model with `--model`."
    );
}

/// A refusal after buffered (unflushed) partial text discards it: the
/// `FinishReason::Refused` contract says partial output must not persist.
#[test]
fn test_refused_discards_buffered_partial_text() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("explain X"));
    // Partial assistant text streams but never flushes before the refusal.
    coordinator.handle_event(&mut stream, Event::message(0, "Here is the par"));
    coordinator.handle_event(
        &mut stream,
        Event::Finished(FinishReason::Refused {
            category: Some("cyber".to_string()),
            explanation: Some("declined".to_string()),
        }),
    );

    assert!(
        !stream.iter().any(ConversationEvent::is_chat_response),
        "refusal must discard partial assistant output"
    );
    // The user's request is retained.
    assert!(stream.iter().any(ConversationEvent::is_chat_request));
}

/// A refusal after *flushed* partial text also discards it: the block was
/// already pushed into the stream during streaming, so the refused path must
/// remove it, not just drop the buffer.
#[test]
fn test_refused_discards_flushed_partial_text() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("explain X"));
    coordinator.handle_event(&mut stream, Event::message(0, "A complete sentence."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    // Sanity: the flushed block reached the stream before the refusal.
    assert!(stream.iter().any(ConversationEvent::is_chat_response));

    coordinator.handle_event(
        &mut stream,
        Event::Finished(FinishReason::Refused {
            category: None,
            explanation: None,
        }),
    );

    assert!(
        !stream.iter().any(ConversationEvent::is_chat_response),
        "refusal must discard already-flushed partial assistant output"
    );
    assert!(stream.iter().any(ConversationEvent::is_chat_request));
}

/// A response that failed its schema and called no tools is discarded and sent
/// again, once per turn.
/// The second failure ends the turn.
#[test]
fn schema_mismatch_without_tool_calls_resends_once() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("extract the name"));
    coordinator.handle_event(&mut stream, Event::message(0, "Thinking it over."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::structured(1, "{\"name\": \"Al"));

    let first =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));

    assert!(matches!(first.action, Action::Resend));
    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);
    assert!(!stream.iter().any(ConversationEvent::is_chat_response));
    assert!(stream.iter().any(ConversationEvent::is_chat_request));

    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Al"));
    let second =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));
    printer.flush();

    assert!(matches!(second.action, Action::Done));
    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    assert!(!stream.iter().any(ConversationEvent::is_chat_response));
    // The resent response continues under the header the first one printed.
    assert_eq!(
        err.lock().as_str(),
        format!(
            "{HEADER}The model's response did not match its schema and was discarded. Sending the \
             request again.\nThe model's response did not match its schema and was discarded.\n"
        )
    );
}

/// A response that failed its schema is unusable as a whole: tool calls that
/// finished before the failure are discarded with the rest rather than run, and
/// the request is sent again.
#[test]
fn schema_mismatch_discards_finished_tool_calls_and_resends() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("read both files"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call_1", "read"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{\"path\": \"a\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::message(1, "Now the second fi"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(2, "call_2", "write"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(2, "{\"pa"));

    let outcome =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));
    printer.flush();

    assert!(matches!(outcome.action, Action::Resend));
    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);
    assert!(!stream.iter().any(ConversationEvent::is_tool_call_request));
    assert!(!stream.iter().any(ConversationEvent::is_chat_response));
    assert_eq!(
        err.lock().as_str(),
        format!(
            "{HEADER}The model's response did not match its schema and was discarded. Sending the \
             request again.\n"
        )
    );
}

/// A call that finished streaming can ask its question before the response
/// fails its schema.
/// The discard reaches past that question, so neither the call nor its question
/// survives into the resend, and nothing is left to execute.
#[test]
fn schema_mismatch_discards_a_question_asked_during_the_response() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("edit both files"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call_1", "edit"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{\"path\": \"a\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    // The tool coordinator records the call's question while the response
    // still streams.
    stream
        .current_turn_mut()
        .add_inquiry_request(InquiryRequest::new(
            "call_1.confirm",
            InquirySource::tool("edit"),
            InquiryQuestion::boolean("Overwrite a?".into()),
        ))
        .add_inquiry_response(InquiryResponse::boolean("call_1.confirm", true))
        .build()
        .unwrap();
    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call_2", "edit"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, "{\"pa"));

    let first =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));

    assert!(matches!(first.action, Action::Resend));
    assert!(!stream.iter().any(ConversationEvent::is_tool_call_request));
    assert!(!stream.iter().any(ConversationEvent::is_inquiry_request));
    assert!(!stream.iter().any(ConversationEvent::is_inquiry_response));

    // The same again on the last allowed attempt: the turn ends, and does not
    // go on to execute the call.
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call_3", "edit"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{\"path\": \"a\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    stream
        .current_turn_mut()
        .add_inquiry_request(InquiryRequest::new(
            "call_3.confirm",
            InquirySource::tool("edit"),
            InquiryQuestion::boolean("Overwrite a?".into()),
        ))
        .build()
        .unwrap();
    let second =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));

    assert!(matches!(second.action, Action::Done));
    assert!(!stream.iter().any(ConversationEvent::is_tool_call_request));
    assert!(!stream.iter().any(ConversationEvent::is_inquiry_request));
}

/// In JSON mode a tool call that finished before the response failed its schema
/// is never emitted: a consumer pairing requests with results gets no request
/// that nothing answers.
#[test]
fn schema_mismatch_emits_no_discarded_tool_call() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _err) = Printer::memory(OutputFormat::Json);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("read both files"));
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "call_1", "read"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(0, "{\"path\": \"a\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call_2", "read"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, "{\"pa"));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));
    coordinator.handle_event(&mut stream, Event::message(0, "Both files are empty."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    printer.flush();

    // Records carry the wall-clock time they were emitted at.
    let records = out
        .lock()
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).unwrap();
            record.as_object_mut().unwrap().remove("timestamp");
            record
        })
        .collect::<Vec<_>>();
    assert_eq!(records, [
        json!({"type": "chat_request", "content": "read both files"}),
        json!({"type": "chat_response", "message": "Both files are empty."}),
    ]);
}

/// A schema failure discards only the response it ended: earlier tool rounds in
/// the same turn, with their calls and results, are kept.
#[test]
fn schema_mismatch_keeps_earlier_tool_rounds() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, _err) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("read the file"));
    coordinator.handle_event(&mut stream, Event::message(0, "Reading it."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call_1", "read"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, "{\"path\": \"a\"}"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    coordinator.handle_tool_responses(&mut stream, vec![ToolCallResponse {
        id: "call_1".into(),
        result: Ok("contents".into()),
    }]);

    coordinator.handle_event(&mut stream, Event::message(0, "Now the second."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call_2", "read"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, "{\"path\": \"b\"}"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    let outcome =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));

    assert!(matches!(outcome.action, Action::Resend));
    assert_eq!(
        stream
            .iter()
            .map(|event| match &event.kind {
                EventKind::ChatRequest(request) => format!("request: {}", request.content),
                EventKind::ChatResponse(ChatResponse::Message { message }) => {
                    format!("response: {message}")
                }
                EventKind::ToolCallRequest(call) => format!("call: {}", call.id),
                EventKind::ToolCallResponse(response) => format!("result: {}", response.id),
                _ => String::new(),
            })
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>(),
        [
            "request: read the file",
            "response: Reading it.",
            "call: call_1",
            "result: call_1",
        ]
    );
}

/// Structured output that failed its schema never reaches stdout, even when its
/// block closed before the provider reported the failure; only the answer to
/// the resent request does.
#[test]
fn schema_mismatch_prints_only_the_accepted_structured_answer() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("extract the name"));
    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Al"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    let first =
        coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));
    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Alice\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    let second = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    printer.flush();

    assert!(matches!(first.action, Action::Resend));
    assert!(matches!(second.action, Action::Done));
    assert_eq!(
        strip_ansi(out.lock().as_str()),
        "```json\n{\"name\": \"Alice\"}\n```\n"
    );
}

/// In JSON mode the discarded answer is never emitted either: only the answer
/// to the resent request becomes an NDJSON record.
#[test]
fn schema_mismatch_emits_only_the_accepted_structured_answer() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _err) = Printer::memory(OutputFormat::Json);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("extract the name"));
    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Al"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::SchemaMismatch));
    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Alice\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    printer.flush();

    // Records carry the wall-clock time they were emitted at.
    let records = out
        .lock()
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).unwrap();
            record.as_object_mut().unwrap().remove("timestamp");
            record
        })
        .collect::<Vec<_>>();
    assert_eq!(records, [
        json!({"type": "chat_request", "content": "extract the name"}),
        json!({"type": "chat_response", "data": {"name": "Alice"}}),
    ]);
}

/// A max-tokens finish surfaces a chrome notice on stderr, never on stdout.
#[test]
fn test_max_tokens_finish_emits_chrome_notice() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::MaxTokens));
    printer.flush();

    let chrome = err.lock();
    assert!(
        chrome.contains("max output tokens"),
        "truncation notice should be on stderr.\nstderr:\n{chrome}"
    );
    drop(chrome);

    let stdout = out.lock();
    assert!(
        !stdout.contains("max output tokens"),
        "notice must not leak onto stdout.\nstdout:\n{stdout}"
    );
}

/// In JSON mode the notice is suppressed: it must not reach stderr, and stdout
/// carries only the NDJSON conversation events.
/// This guards the printer/sink split in `TurnCoordinator::new`.
#[test]
fn test_max_tokens_finish_suppressed_in_json_mode() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Json);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        printer.clone(),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::MaxTokens));
    printer.flush();

    // The notice is chrome; in JSON mode it goes to the sink, so stderr is empty.
    let chrome = err.lock();
    assert!(
        chrome.is_empty(),
        "JSON mode must not emit chrome to stderr.\nstderr:\n{chrome}"
    );
    drop(chrome);

    // stdout carries the NDJSON conversation events and never the notice.
    let stdout = out.lock();
    assert!(
        !stdout.contains("max output tokens"),
        "notice must never reach stdout.\nstdout:\n{stdout}"
    );
    assert!(
        stdout.contains("test"),
        "stdout should contain the NDJSON conversation events.\nstdout:\n{stdout}"
    );
}

#[test]
fn test_transitions_to_complete_no_tools() {
    let mut _turn_state = TurnState::default();
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Simulate message
    coordinator.handle_event(&mut stream, Event::message(0, "Hi"));

    let action = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    match action.action {
        Action::Done => {}
        _ => panic!("Expected Done action"),
    }
}

#[test]
fn test_continues_after_tool_execution() {
    let mut _turn_state = TurnState::default();
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    // Drive the coordinator to Executing by simulating a tool call in the
    // stream, then test that handle_tool_responses transitions back to
    // Streaming.
    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Simulate LLM producing a tool call (Part + Flush + Finished).
    coordinator.handle_event(&mut stream, Event::tool_call_start(0, "1", "t"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.current_phase(), TurnPhase::Executing);

    // Handle responses
    let responses = vec![ToolCallResponse {
        id: "1".into(),
        result: Ok("output".into()),
    }];

    let action = coordinator.handle_tool_responses(&mut stream, responses);

    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);
    match action {
        Action::SendFollowUp => {}
        _ => panic!("Expected SendFollowUp action"),
    }

    // Stream has: TurnStart + ChatRequest + ToolCallRequest + ToolCallResponse
    assert_eq!(stream.len(), 4);
}

#[test]
fn test_peek_partial_events() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Initially no partial content
    assert_eq!(coordinator.peek_partial_events(), [] as [ChatResponse; 0]);

    // Add a partial message (not flushed)
    coordinator.handle_event(&mut stream, Event::message(0, "Hello "));
    coordinator.handle_event(&mut stream, Event::message(0, "world"));

    // Should have partial content as a Message response
    let partial = coordinator.peek_partial_events();
    assert_eq!(partial.len(), 1);
    assert!(
        matches!(&partial[0], ChatResponse::Message { message } if message == "Hello world"),
        "got {partial:?}"
    );

    // Flush clears the buffer
    coordinator.handle_event(&mut stream, Event::flush(0));
    assert_eq!(coordinator.peek_partial_events(), [] as [ChatResponse; 0]);
}

#[test]
fn test_complete_early_commits_partials() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Unflushed partial content sits in the event builder.
    coordinator.handle_event(&mut stream, Event::message(0, "partial answer"));
    let len_before = stream.len();

    coordinator.complete_early(&mut stream);

    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    // The partial message was committed to the stream.
    assert_eq!(stream.len(), len_before + 1);
}

fn event_kinds(stream: &ConversationStream) -> Vec<&'static str> {
    stream
        .iter()
        .map(|entry| {
            if entry.is_turn_start() {
                "TurnStart"
            } else if entry.is_chat_request() {
                "ChatRequest"
            } else if entry.as_chat_response().is_some() {
                "ChatResponse"
            } else {
                "other"
            }
        })
        .collect()
}

#[test]
fn restarting_an_unanswered_turn_records_the_model_before_the_request() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );
    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    let picked: ModelIdConfig = "test/picked".parse().unwrap();
    assert!(coordinator.restart_turn_on(&mut stream, &picked));

    assert_eq!(event_kinds(&stream), ["TurnStart", "ChatRequest"]);
    let first = stream.first().unwrap();
    assert_eq!(first.config.assistant.model.id.to_string(), "test/picked");
}

#[test]
fn a_turn_with_a_response_is_not_restarted() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );
    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    coordinator.handle_event(&mut stream, Event::message(0, "answer"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    let model_before = stream
        .config()
        .unwrap()
        .assistant
        .model
        .id
        .resolved()
        .unwrap()
        .to_string();

    let picked: ModelIdConfig = "test/picked".parse().unwrap();
    assert!(!coordinator.restart_turn_on(&mut stream, &picked));

    assert_eq!(event_kinds(&stream), [
        "TurnStart",
        "ChatRequest",
        "ChatResponse"
    ]);
    assert_eq!(
        stream
            .config()
            .unwrap()
            .assistant
            .model
            .id
            .resolved()
            .unwrap()
            .to_string(),
        model_before
    );
}

#[test]
fn a_turn_with_partial_content_is_not_restarted() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );
    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    coordinator.handle_event(&mut stream, Event::message(0, "partial"));

    let picked: ModelIdConfig = "test/picked".parse().unwrap();
    assert!(!coordinator.restart_turn_on(&mut stream, &picked));

    assert_eq!(event_kinds(&stream), ["TurnStart", "ChatRequest"]);
    assert_eq!(coordinator.peek_partial_events().len(), 1);
}

#[test]
fn test_complete_early_without_partials() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));
    let len_before = stream.len();

    coordinator.complete_early(&mut stream);

    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    assert_eq!(stream.len(), len_before);
}

#[test]
fn test_buffered_markdown_flushed_before_tool_call() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // LLM sends a partial markdown line (no trailing newline / block boundary)
    coordinator.handle_event(
        &mut stream,
        Event::message(0, "Now wire the config into `ChatResponseRenderer`:"),
    );

    // The assistant role header is emitted on the first chunk, but the
    // partial markdown content itself is still in the buffer waiting for
    // a complete block.
    printer.flush();
    assert!(
        !out.lock().contains("Now wire the config"),
        "Partial markdown content should still be buffered, got: {:?}",
        *out.lock()
    );

    // The turn loop resolves the tool-call boundary before dispatching a tool
    // start; the boundary drains the buffered markdown so it lands before the
    // tool header.
    coordinator.enter_tool_call(true);

    // The buffered markdown should now be flushed
    printer.flush();
    assert!(
        out.lock().contains("Now wire the config"),
        "Expected buffered markdown to be flushed at the tool-call boundary, got: {:?}",
        *out.lock()
    );
}

#[test]
fn test_prepare_continuation() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Add partial content
    coordinator.handle_event(&mut stream, Event::message(0, "Partial"));
    assert_ne!(coordinator.peek_partial_events(), [] as [ChatResponse; 0]);

    // Prepare continuation resets state
    coordinator.prepare_continuation();

    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);
    assert_eq!(coordinator.peek_partial_events(), [] as [ChatResponse; 0]);
}

/// Tests the multi-part tool call flow: an initial Part with name+id (empty
/// arguments) marks the tool as "preparing", and the Flush after the final Part
/// appends the complete request to the conversation stream.
/// The state machine transitions to Executing on Finished if any unresponded
/// tool-call request is in the current turn.
#[test]
fn test_multi_part_tool_call_deferred_to_flush() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    let tool_call_count = |stream: &ConversationStream| {
        stream
            .iter()
            .filter(|e| e.as_tool_call_request().is_some())
            .count()
    };

    // First Part: name + id (from content_block_start)
    coordinator.handle_event(
        &mut stream,
        Event::tool_call_start(1, "call_99", "fs_create_file"),
    );

    // Not appended to the stream yet (no flush)
    assert_eq!(tool_call_count(&stream), 0);

    // Argument chunks arrive incrementally
    coordinator.handle_event(
        &mut stream,
        Event::tool_call_args(1, r#"{"path": "test.rs"}"#),
    );

    // Still not in the stream (no flush yet)
    assert_eq!(tool_call_count(&stream), 0);

    // Flush finalizes the tool call and appends it to the stream
    coordinator.handle_event(&mut stream, Event::flush(1));
    let requests: Vec<_> = stream
        .iter()
        .filter_map(|e| e.as_tool_call_request())
        .cloned()
        .collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].id, "call_99");
    assert_eq!(requests[0].name, "fs_create_file");
    assert_eq!(requests[0].arguments["path"], "test.rs");

    // Finish should transition to Executing because there's an unresponded
    // tool-call request in the current turn.
    let action = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.current_phase(), TurnPhase::Executing);
    assert!(
        matches!(action.action, Action::ExecuteTools),
        "expected ExecuteTools, got {action:?}"
    );
}

#[test]
fn test_structured_output_rendered_as_json_code_fence() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest {
        content: "Extract contacts".into(),
        schema: Some(Map::from_iter([("type".into(), json!("object"))])),
        resources: vec![],
        author: None,
    });

    // Streamed structured chunks
    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\""));
    coordinator.handle_event(&mut stream, Event::structured(0, ": \"Alice\"}"));

    coordinator.handle_event(&mut stream, Event::flush(0));
    let action = coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let output = out.lock().clone();

    // Should render as a fenced JSON code block
    assert!(
        output.contains("```json\n"),
        "Expected opening code fence, got: {output:?}"
    );
    assert!(
        output.contains("{\"name\": \"Alice\"}"),
        "Expected JSON content, got: {output:?}"
    );
    assert!(
        output.contains("\n```\n"),
        "Expected closing code fence, got: {output:?}"
    );

    // Turn should complete
    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    assert!(matches!(action.action, Action::Done));
}

#[test]
fn test_structured_output_persisted_with_parsed_json() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest {
        content: "Extract contacts".into(),
        schema: Some(Map::from_iter([("type".into(), json!("object"))])),
        resources: vec![],
        author: None,
    });

    coordinator.handle_event(&mut stream, Event::structured(0, "{\"name\": \"Alice\"}"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    // The flushed event should contain parsed JSON, not a string.
    let data = stream
        .iter()
        .rev()
        .find_map(|e| {
            e.as_chat_response()
                .and_then(ChatResponse::as_structured_data)
                .cloned()
        })
        .unwrap();

    assert_eq!(data, json!({"name": "Alice"}));
}

#[test]
fn test_structured_not_routed_to_chat_renderer() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, _) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    // Send a structured chunk — it must NOT go through the markdown formatter.
    coordinator.handle_event(&mut stream, Event::structured(0, "# heading"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let output = out.lock().clone();

    // The chat renderer would have formatted "# heading" as a styled header.
    // The structured renderer outputs it raw inside a code fence.
    assert!(
        output.contains("# heading"),
        "Expected raw text (not markdown-formatted), got: {output:?}"
    );
    assert!(
        output.contains("```json"),
        "Expected code fence, got: {output:?}"
    );
}

/// Regression: if the user interrupts before any chunk has arrived and chooses
/// Continue, the next assistant event MUST emit a fresh role header.
/// The previous behaviour forced `assistant_header_rendered = true` in
/// `reset_for_continuation`, which suppressed the header unconditionally and
/// left the resumed output without a `── jp …` boundary.
#[test]
fn interrupt_continue_before_first_chunk_emits_assistant_header_on_resume() {
    let mut stream = ConversationStream::new_test();
    let (printer, out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        None,
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("hello"));

    // No chunks have arrived yet — the assistant header has NOT been emitted.
    coordinator.handle_streaming_interrupt(InterruptAction::Continue, &mut stream);

    // Resumed cycle delivers its first chunk.
    coordinator.handle_event(&mut stream, Event::message(0, "hi there"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let chrome = strip_ansi(&err.lock());
    assert!(
        chrome.contains("\u{2500}\u{2500} jp "),
        "resumed assistant content must be preceded by a `── jp` header, got: {chrome:?}"
    );

    // The header is framing, so stdout carries the answer and nothing else.
    assert_eq!(*out.lock(), "hi there\n\n");
}

/// Regression: a Reply interrupt the terminal never saw inserts a new
/// `ChatRequest` boundary that live mode must echo: a labeled user header AND a
/// fresh assistant header for the following content, matching what replay
/// renders for this `ChatRequest`.
#[test]
fn an_unseen_interrupt_reply_renders_a_user_header_for_the_new_request() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        Some("alice".into()),
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("first question"));

    // Some assistant content arrives so the assistant header is emitted.
    coordinator.handle_event(&mut stream, Event::message(0, "partial answer"));

    // User interrupts with a follow-up reply composed in the external editor,
    // which took over the screen and gave it back with nothing rendered here.
    coordinator.handle_streaming_interrupt(
        InterruptAction::Reply {
            content: "actually, ignore that".into(),
            echo: true,
        },
        &mut stream,
    );

    // Resumed cycle delivers the new assistant content.
    coordinator.handle_event(&mut stream, Event::message(1, "new answer"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let chrome = strip_ansi(&err.lock());

    // The labeled user header for the Reply must show up between the
    // partial answer and the resumed assistant content.
    let alice_idx = chrome
        .find("\u{2500}\u{2500} alice ")
        .unwrap_or_else(|| panic!("expected a `── alice` header for the Reply, got: {chrome:?}"));

    // And a fresh assistant header must follow the user boundary.
    let after_alice = &chrome[alice_idx..];
    assert!(
        after_alice.contains("\u{2500}\u{2500} jp "),
        "expected a fresh `── jp` header after the Reply, got: {chrome:?}"
    );
}

/// An inline-composed Reply is already visible in scrollback on the widget's
/// own line, so live mode must NOT echo a labeled user header for it — but the
/// next assistant chunk must still open with a fresh assistant header.
#[test]
fn interrupt_reply_inline_skips_user_header_but_resets_assistant_header() {
    let mut stream = ConversationStream::new_test();
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = Arc::new(printer);
    let mut coordinator = TurnCoordinator::new(
        Arc::clone(&printer),
        AppConfig::new_test().style,
        Some("alice".into()),
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("first question"));

    // Some assistant content arrives so the assistant header is emitted.
    coordinator.handle_event(&mut stream, Event::message(0, "partial answer"));

    // User interrupts with a follow-up reply submitted from the inline widget.
    coordinator.handle_streaming_interrupt(
        InterruptAction::Reply {
            content: "actually, ignore that".into(),
            echo: false,
        },
        &mut stream,
    );

    // Resumed cycle delivers the new assistant content.
    coordinator.handle_event(&mut stream, Event::message(1, "new answer"));
    coordinator.handle_event(&mut stream, Event::flush(1));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    printer.flush();
    let chrome = strip_ansi(&err.lock());

    // No echoed user header: the widget's own line is the live rendering.
    assert!(
        !chrome.contains("\u{2500}\u{2500} alice "),
        "expected no `── alice` header for an inline reply, got: {chrome:?}"
    );

    // The reply still lands in the stream as a `ChatRequest`.
    assert!(
        stream
            .iter()
            .filter_map(|e| e.as_chat_request())
            .any(|r| r.content == "actually, ignore that"),
        "expected the inline reply recorded as a ChatRequest"
    );

    // And the resumed assistant content opens with a fresh `── jp` header:
    // one for the partial answer, a second after the inline reply.
    assert_eq!(
        chrome.matches("\u{2500}\u{2500} jp ").count(),
        2,
        "expected two `── jp` headers (partial answer + resumed content), got: {chrome:?}"
    );
}

/// Regression: interrupting mid-reasoning and replying must preserve the
/// partial reasoning as a `ChatResponse::Reasoning` event, committed before the
/// user's reply.
/// Dropping it made the model re-reason from scratch on resume, leaving the
/// user's interjection orphaned against reasoning the model no longer has.
#[test]
fn interrupt_reply_during_reasoning_preserves_partial_reasoning() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        Some("alice".into()),
        None,
        Some("anthropic/test".into()),
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("first question"));

    // The assistant is mid-reasoning when the user interrupts: reasoning
    // chunks have arrived, but no Flush and no message text.
    coordinator.handle_event(&mut stream, Event::reasoning(0, "I should consider "));
    coordinator.handle_event(&mut stream, Event::reasoning(0, "the trade-offs"));

    coordinator.handle_streaming_interrupt(
        InterruptAction::Reply {
            content: "actually, do X instead".into(),
            echo: false,
        },
        &mut stream,
    );

    // The partial reasoning is committed as a Reasoning event...
    let responses: Vec<_> = stream
        .iter()
        .filter_map(|e| e.as_chat_response().cloned())
        .collect();
    assert_eq!(
        responses.len(),
        1,
        "expected one reasoning response, got {responses:?}"
    );
    assert!(
        matches!(
            &responses[0],
            ChatResponse::Reasoning { reasoning } if reasoning == "I should consider the trade-offs"
        ),
        "expected partial reasoning preserved, got {responses:?}"
    );

    // ...and the reply lands after it as a new user request.
    let requests: Vec<_> = stream.iter().filter_map(|e| e.as_chat_request()).collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].content, "actually, do X instead");

    // The reasoning must precede the reply in the stream.
    let order: Vec<_> = stream
        .iter()
        .filter_map(|e| {
            if e.as_chat_response().is_some() {
                Some("response")
            } else if e.as_chat_request().is_some() {
                Some("request")
            } else {
                None
            }
        })
        .collect();
    assert_eq!(order, ["request", "response", "request"]);
}

/// A `Flush` that produces a `ToolCallRequest` surfaces it as a committed
/// event.
/// The shell uses this signal directly instead of inspecting the stream tail,
/// so the dispatch trigger is unambiguous.
#[test]
fn flush_producing_tool_call_surfaces_request_as_committed_event() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    coordinator.handle_event(
        &mut stream,
        Event::tool_call_start(1, "call_42", "fs_read_file"),
    );
    coordinator.handle_event(
        &mut stream,
        Event::tool_call_args(1, r#"{"path":"foo.rs"}"#),
    );

    let action = coordinator.handle_event(&mut stream, Event::flush(1));

    assert!(matches!(action.action, Action::Continue));
    match action.committed {
        CommittedEvent::ToolCallRequest(req) => {
            assert_eq!(req.id, "call_42");
            assert_eq!(req.name, "fs_read_file");
            assert_eq!(req.arguments["path"], "foo.rs");
        }
        other => panic!("expected committed ToolCallRequest, got {other:?}"),
    }
}

/// A tool call flushed with invalid argument JSON is recorded in the stream
/// with empty arguments and surfaced as `CommittedEvent::InvalidToolCall`.
#[test]
fn flush_of_invalid_tool_call_arguments_surfaces_the_call_as_invalid() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    coordinator.handle_event(
        &mut stream,
        Event::tool_call_start(1, "call_42", "fs_modify_file")
            .with_metadata_field("signature", "sig_1"),
    );
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, r#"{"path": "src/ma"#));

    let outcome = coordinator.handle_event(&mut stream, Event::flush(1));

    assert!(matches!(outcome.action, Action::Continue));
    assert_eq!(
        outcome.committed,
        CommittedEvent::InvalidToolCall(InvalidToolCall {
            id: "call_42".into(),
            name: "fs_modify_file".into(),
            arguments_json: r#"{"path": "src/ma"#.into(),
            reason: InvalidArguments::Truncated(
                "EOF while parsing a string at line 1 column 16".into()
            ),
            metadata: Map::from_iter([("signature".to_owned(), json!("sig_1"))]),
        })
    );

    // The recorded request carries no arguments, and keeps the metadata the
    // provider attached to the call.
    let recorded: Vec<_> = stream.iter().filter(|e| e.is_tool_call_request()).collect();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].as_tool_call_request(),
        Some(&ToolCallRequest {
            id: "call_42".into(),
            name: "fs_modify_file".into(),
            arguments: Map::new(),
        })
    );
    assert_eq!(
        Value::Object(recorded[0].metadata.clone()),
        json!({"signature": "sig_1"})
    );
}

/// A rejected call without an ID is dropped rather than recorded, because no
/// tool response could be paired with it.
#[test]
fn an_invalid_tool_call_without_an_id_is_not_recorded() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "", "fs_modify_file"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, r#"{"path": "src/ma"#));

    let outcome = coordinator.handle_event(&mut stream, Event::flush(1));

    assert!(matches!(outcome.action, Action::Continue));
    assert_eq!(outcome.committed, CommittedEvent::None);
    assert_eq!(
        stream.iter().filter(|e| e.is_tool_call_request()).count(),
        0
    );
}

/// A rejected call without a tool name is dropped rather than recorded.
#[test]
fn an_invalid_tool_call_without_a_name_is_not_recorded() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    coordinator.handle_event(&mut stream, Event::tool_call_start(1, "call_42", ""));
    coordinator.handle_event(&mut stream, Event::tool_call_args(1, r#"{"path": "src/ma"#));

    let outcome = coordinator.handle_event(&mut stream, Event::flush(1));

    assert!(matches!(outcome.action, Action::Continue));
    assert_eq!(outcome.committed, CommittedEvent::None);
    assert_eq!(
        stream.iter().filter(|e| e.is_tool_call_request()).count(),
        0
    );
}

/// Regression for the duplicate-render bug: a second `Flush` after the
/// tool-call buffer has already been drained must NOT re-fire dispatch.
/// The previous implementation inferred dispatch from the stream tail, which
/// kept pointing at the prior `ToolCallRequest`; the new contract drives
/// dispatch off `EventBuilder::handle_flush`, which is idempotent.
#[test]
fn duplicate_flush_after_tool_call_does_not_surface_request() {
    let mut stream = ConversationStream::new_test();
    let (printer, _, _) = Printer::memory(OutputFormat::Text);
    let mut coordinator = TurnCoordinator::new(
        Arc::new(printer),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );

    coordinator.start_turn(&mut stream, ChatRequest::from("test"));

    coordinator.handle_event(&mut stream, Event::tool_call_start(2, "call_xyz", "run_me"));
    coordinator.handle_event(&mut stream, Event::tool_call_args(2, "{}"));

    // First flush legitimately produces the tool call.
    let first = coordinator.handle_event(&mut stream, Event::flush(2));
    assert!(
        matches!(first.action, Action::Continue),
        "first flush should continue the stream, got {first:?}"
    );
    assert!(
        matches!(first.committed, CommittedEvent::ToolCallRequest(_)),
        "first flush should surface the request, got {first:?}"
    );

    // Second flush of the same index — the kind a misbehaving provider
    // would emit — must be a no-op for dispatch. The stream tail is
    // still a `ToolCallRequest`, but that's no longer the dispatch
    // signal.
    let second = coordinator.handle_event(&mut stream, Event::flush(2));
    assert!(
        matches!(second.action, Action::Continue),
        "duplicate flush should continue the stream, got {second:?}"
    );
    assert!(
        matches!(second.committed, CommittedEvent::None),
        "duplicate flush must NOT re-dispatch, got {second:?}"
    );

    // And the stream still has exactly one tool-call request — the
    // second flush did not append anything.
    let tool_calls = stream
        .iter()
        .filter(|e| e.as_tool_call_request().is_some())
        .count();
    assert_eq!(tool_calls, 1);
}

fn streaming_coordinator(stream: &mut ConversationStream) -> TurnCoordinator {
    let mut coordinator = TurnCoordinator::new(
        Arc::new(Printer::sink()),
        AppConfig::new_test().style,
        None,
        None,
        None,
    );
    coordinator.start_turn(stream, ChatRequest::from("test"));
    coordinator
}

#[test]
fn a_turn_the_assistant_finishes_ends_as_finished() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.handle_event(&mut stream, Event::message(0, "Hi"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    assert_eq!(coordinator.ending(), TurnEnding::Finished);
}

#[test]
fn a_turn_stopped_mid_stream_ends_as_stopped() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.handle_event(&mut stream, Event::message(0, "Hal"));
    coordinator.handle_streaming_interrupt(InterruptAction::Stop, &mut stream);

    assert_eq!(coordinator.current_phase(), TurnPhase::Complete);
    assert_eq!(coordinator.ending(), TurnEnding::Stopped);
}

#[test]
fn a_turn_completed_early_between_phases_ends_as_stopped() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.complete_early(&mut stream);

    assert_eq!(coordinator.ending(), TurnEnding::Stopped);
}

#[test]
fn a_turn_aborted_mid_stream_ends_as_aborted() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.handle_event(&mut stream, Event::message(0, "Hal"));
    coordinator.handle_streaming_interrupt(InterruptAction::Abort, &mut stream);

    assert_eq!(coordinator.current_phase(), TurnPhase::Aborted);
    assert_eq!(coordinator.ending(), TurnEnding::Aborted);
}

#[test]
fn a_stop_after_the_assistant_finished_leaves_the_turn_finished() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.handle_event(&mut stream, Event::message(0, "Hi"));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));
    coordinator.handle_streaming_interrupt(InterruptAction::Stop, &mut stream);
    coordinator.complete_early(&mut stream);

    assert_eq!(coordinator.ending(), TurnEnding::Finished);
}

#[test]
fn a_reply_after_a_stop_leaves_the_turn_to_end_on_its_own() {
    let mut stream = ConversationStream::new_test();
    let mut coordinator = streaming_coordinator(&mut stream);

    coordinator.complete_early(&mut stream);
    coordinator.handle_streaming_interrupt(
        InterruptAction::Reply {
            content: "go on".into(),
            echo: false,
        },
        &mut stream,
    );
    assert_eq!(coordinator.current_phase(), TurnPhase::Streaming);

    coordinator.handle_event(&mut stream, Event::message(0, "Done."));
    coordinator.handle_event(&mut stream, Event::flush(0));
    coordinator.handle_event(&mut stream, Event::Finished(FinishReason::Completed));

    assert_eq!(coordinator.ending(), TurnEnding::Finished);
}
