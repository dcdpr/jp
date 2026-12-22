//! Withholds tool calls and structured output until Anthropic accepts them.
//!
//! Models later than Claude 5.5 check a response against its schemas only when
//! the response ends: a tool call or structured block that finished streaming
//! can still belong to a response that ends with `stop_reason:
//! "schema_enforcement_failed"`, which must be discarded whole.
//! A response that is cut short can also hold a tool call that looks finished
//! but has an incomplete value in its arguments.
//! Consumers act on a finished tool call as soon as its [`Event::Flush`]
//! arrives, so [`withhold_until_accepted`] delays that event until the response
//! completes.
//!
//! [`checks_schemas_late`] reports whether a request needs the gate.
//!
//! See:
//!
//! - <https://platform.claude.com/docs/en/build-with-claude/structured-outputs/output-that-never-matches>
//! - <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use#streaming-strict-tool-calls>

use std::{collections::HashSet, mem};

use async_anthropic::types::{CreateMessagesRequest, Tool};
use async_stream::stream;
use futures::StreamExt as _;

use super::model_overrides;
use crate::{
    event::{Event, EventPart, FinishReason},
    model::ModelDetails,
    stream::EventStream,
};

/// Whether a response to `request` can fail its schemas after a tool call or
/// structured block has finished streaming.
///
/// Requires a structured output format or a strict tool in `request`.
/// Assumes that the model checks late unless the model catalog says that it
/// guarantees its schemas.
pub(super) fn checks_schemas_late(model: &ModelDetails, request: &CreateMessagesRequest) -> bool {
    let has_schema = request
        .output_config
        .as_ref()
        .is_some_and(|config| config.format.is_some())
        || request
            .tools
            .iter()
            .any(|tool| matches!(tool, Tool::Custom(tool) if tool.strict == Some(true)));

    has_schema
        && !model_overrides(&model.id.name).is_some_and(|overrides| overrides.guarantees_schemas)
}

/// Withhold the actionable events of each response in `events` until the
/// response is accepted.
///
/// Reasoning, messages, and tool-call parts are forwarded as they arrive.
/// The flush of a tool call and all structured output are withheld, and so is
/// any content that follows them, which keeps flushes in index order.
///
/// How the response ends decides what happens to the withheld events:
///
/// - [`FinishReason::Completed`], or the start of another response, releases
///   them.
/// - [`FinishReason::Refused`], an error, or no terminal event drops them.
/// - Any other [`FinishReason`] cut the response short.
///   Tool-call flushes are dropped, which leaves those calls incomplete for the
///   consumer, and all other events are released.
///
/// Each withheld event is replaced by an [`Event::KeepAlive`], so a downstream
/// idle timeout does not mistake a withheld response for a silent connection.
pub(super) fn withhold_until_accepted(mut events: EventStream) -> EventStream {
    Box::pin(stream! {
        let mut gate = Gate::default();
        while let Some(item) = events.next().await {
            let event = match item {
                Ok(event) => event,
                Err(error) => {
                    yield Err(error);
                    break;
                }
            };

            let released = gate.admit(event);
            if released.is_empty() {
                yield Ok(Event::KeepAlive);
            }
            for event in released {
                yield Ok(event);
            }
        }
    })
}

/// The events withheld from the current response.
#[derive(Debug, Default)]
struct Gate {
    /// Indices of the tool calls in the response.
    tool_calls: HashSet<usize>,

    withheld: Vec<Event>,
}

impl Gate {
    /// Return the events to forward now that `event` has arrived, or an empty
    /// list if `event` is withheld.
    fn admit(&mut self, event: Event) -> Vec<Event> {
        let withhold = match &event {
            Event::Part {
                index,
                part: EventPart::ToolCall(_),
                ..
            } => {
                self.tool_calls.insert(*index);
                false
            }
            Event::Part {
                part: EventPart::Structured(_),
                ..
            } => true,
            Event::Part { .. } => !self.withheld.is_empty(),
            Event::Flush { .. } => self.is_tool_call_flush(&event) || !self.withheld.is_empty(),
            // A provider that opens another response has accepted this one.
            Event::Finished(_) | Event::ResponseStart => {
                let mut released = mem::take(self).settle(&event);
                released.push(event);
                return released;
            }
            Event::Patch(_)
            | Event::KeepAlive
            | Event::ToolCallPending { .. }
            | Event::ToolCallPendingEnd { .. }
            | Event::Notice(_) => false,
        };

        if withhold {
            self.withheld.push(event);
            return vec![];
        }

        vec![event]
    }

    /// Return the withheld events to release for a response that ends with
    /// `end`.
    fn settle(mut self, end: &Event) -> Vec<Event> {
        let mut withheld = mem::take(&mut self.withheld);
        match end {
            Event::Finished(FinishReason::Completed) | Event::ResponseStart => {}
            Event::Finished(FinishReason::Refused { .. }) => withheld.clear(),
            _ => withheld.retain(|event| !self.is_tool_call_flush(event)),
        }

        withheld
    }

    fn is_tool_call_flush(&self, event: &Event) -> bool {
        matches!(event, Event::Flush { index, .. } if self.tool_calls.contains(index))
    }
}

#[cfg(test)]
#[path = "schema_gate_tests.rs"]
mod tests;
