//! Typed Claude adapter notifications and response translation.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Instant,
};

use async_anthropic::types::{CreateMessagesResponse, MessageContent, MessagesStreamEvent, Usage};
use indexmap::IndexSet;
use jp_config::model::id::Name;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::{debug, trace};

use super::{
    Error,
    schema::{
        PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
        RequestPermissionResponse, SessionId, SessionNotification, SessionUpdate, ToolCallStatus,
    },
    transcript::tool_name,
    usage::{CacheContinuity, ModelUsage, RuntimeUsage, UsageLedger},
};
use crate::{
    error::{StreamError, StreamErrorKind, looks_like_context_window_error},
    event::{Event, EventPart, FinishReason, ToolCallPart},
    provider::anthropic::{
        SCHEMA_ENFORCEMENT_FAILED, fallback_refusal, map_event, quota::reset_at,
        schema_enforcement_error,
    },
};

/// The adapter's effective authentication, independent of JP's token store.
///
/// A Claude Code extension rather than an ACP method, so its name is spelled
/// here instead of coming from the schema's method tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AuthUpdate {
    pub auth_status: AgentAuth,
}

impl AuthUpdate {
    pub(super) const METHOD: &'static str = "_auth/status_update";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum AgentAuth {
    Account {
        account: Account,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Account {
    pub plan: String,
}

impl AgentAuth {
    pub(super) fn is_subscription(&self) -> bool {
        matches!(self, Self::Account { account } if matches!(account.plan.as_str(), "Claude Pro" | "Claude Max" | "Claude Ultra" | "pro" | "max" | "ultra"))
    }
}

/// One message from the Claude SDK behind the adapter.
///
/// A Claude Code extension rather than an ACP method, so its name is spelled
/// here instead of coming from the schema's method tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SdkNotification {
    pub session_id: SessionId,
    pub message: SdkMessage,
}

impl SdkNotification {
    pub(super) const METHOD: &'static str = "_claude/sdkMessage";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum SdkMessage {
    System {
        subtype: String,
        #[serde(default)]
        tools: Vec<String>,
    },
    StreamEvent {
        event: MessagesStreamEvent,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
    },
    User {
        message: UserMessage,
    },
    Assistant {
        message: CreateMessagesResponse,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
    },
    RateLimitEvent {
        rate_limit_info: RateLimitInfo,
    },
    Result {
        #[serde(default)]
        usage: Option<Usage>,
        #[serde(default, rename = "modelUsage")]
        model_usage: BTreeMap<String, ModelUsage>,
        #[serde(default)]
        total_cost_usd: Option<f64>,
        subtype: String,
        is_error: bool,
        #[serde(default)]
        errors: Vec<String>,
        #[serde(default)]
        structured_output: Option<Value>,
        #[serde(default)]
        stop_reason: Option<String>,
        #[serde(default)]
        refusal: Option<Value>,
    },
    #[serde(other)]
    Other,
}

/// Subscription quota evidence forwarded by the Claude SDK.
/// Ordinary `rate_limit` assistant errors are insufficient to authorize a
/// different account or paid API access.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RateLimitInfo {
    status: String,
    #[serde(default)]
    resets_at: Option<u64>,
    #[serde(default)]
    rate_limit_type: Option<String>,
    #[serde(default)]
    error_code: Option<String>,
}

impl RateLimitInfo {
    fn rejection(self) -> Option<StreamError> {
        if self.status != "rejected" {
            return None;
        }
        let scope = self.rate_limit_type.filter(|scope| is_usage_window(scope));
        if scope.is_none() && self.error_code.as_deref() != Some("credits_required") {
            return None;
        }
        Some(StreamError::subscription_exhausted(
            "Claude Code subscription limit reached",
            self.resets_at.and_then(reset_at),
            scope,
        ))
    }
}

/// Return whether `scope` names a subscription usage window: `five_hour`,
/// `seven_day`, or a per-family variant such as `seven_day_fable`.
fn is_usage_window(scope: &str) -> bool {
    let family = |window: &str| {
        scope
            .strip_prefix(window)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|family| !family.is_empty())
    };
    matches!(scope, "five_hour" | "seven_day") || family("five_hour") || family("seven_day")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UserMessage {
    content: UserContent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum UserContent {
    Blocks(Vec<UserBlock>),
    Text(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UserBlock {
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: Option<ResultContent>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum ResultContent {
    Text(String),
    Blocks(Vec<ResultBlock>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ResultBlock {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

impl ResultContent {
    fn is_file_reference(&self) -> bool {
        let persisted = |text: &str| text.trim_start().starts_with("<persisted-output>");
        match self {
            Self::Text(text) => persisted(text),
            Self::Blocks(blocks) => blocks
                .iter()
                .any(|block| matches!(block, ResultBlock::Text { text } if persisted(text))),
        }
    }
}

/// One request's translation state.
/// Replay never enters this state as live output.
pub(super) struct State {
    pub session: Option<SessionId>,
    pub live: bool,
    pub authenticated: bool,
    pub pending_tools: HashSet<String>,
    model: Name,
    tools: HashMap<String, String>,
    structured: bool,
    inventory_checked: bool,
    /// Whether Claude Code has streamed a partial message this request.
    ///
    /// JP reads its response entirely from these events; the complete assistant
    /// messages are read for usage only.
    /// Claude Code emits them only when the adapter enables
    /// `includePartialMessages`, which is the adapter's decision rather than
    /// JP's, so a request that never sees one has no response to read and must
    /// say so instead of reporting an empty success.
    partial_messages_seen: bool,
    seen_calls: HashSet<String>,
    observed_names: HashMap<String, String>,
    ignored: HashSet<usize>,
    index_base: usize,
    next_index: usize,
    pub final_events: Option<Vec<Event>>,
    /// Whether JP ended the request before the `session/prompt` RPC completed.
    ///
    /// Because the adapter continues running the prompt after JP stops reading
    /// events, the driver closes the connection when this is set.
    pub stopped: bool,
    /// Preserve notification failures across the JSON-RPC error boundary.
    pub failure: Option<StreamError>,
    usage: UsageLedger,
    cache: CacheContinuity,
    current_message: Option<MessageIdentity>,
    open_tool_blocks: HashSet<usize>,
    pending_previews: IndexSet<String>,
    /// Held until quota metadata or the final SDK result disambiguates it.
    rate_limit_error: Option<String>,

    /// `server_error` reported by Claude Code mid-turn when the API fails
    /// partway through a response: a dropped connection, system sleep, or a
    /// server fault.
    ///
    /// Claude Code preserves the content blocks completed before the failure,
    /// executes any tool calls among them, and continues the turn, so this
    /// error only fails the request if the final SDK result is an error.
    server_error: Option<String>,
}

struct MessageIdentity {
    id: String,
    model: String,
}

impl State {
    pub(super) fn new(model: Name, tools: impl Iterator<Item = String>, structured: bool) -> Self {
        Self {
            session: None,
            live: false,
            authenticated: false,
            pending_tools: HashSet::new(),
            model,
            tools: tools.map(|name| (tool_name(&name), name)).collect(),
            structured,
            inventory_checked: false,
            partial_messages_seen: false,
            seen_calls: HashSet::new(),
            observed_names: HashMap::new(),
            ignored: HashSet::new(),
            index_base: 0,
            next_index: 0,
            final_events: None,
            stopped: false,
            failure: None,
            usage: UsageLedger::default(),
            cache: CacheContinuity::default(),
            current_message: None,
            open_tool_blocks: HashSet::new(),
            pending_previews: IndexSet::new(),
            rate_limit_error: None,
            server_error: None,
        }
    }

    pub(super) fn permission(
        &mut self,
        request: RequestPermissionRequest,
    ) -> Result<(RequestPermissionResponse, Vec<Event>), StreamError> {
        if !self.live
            || self.failure.is_some()
            || !self.authenticated
            || !self.inventory_checked
            || self.session.as_ref() != Some(&request.session_id)
        {
            return Err(StreamError::other(
                "ACP requested tool execution outside an authenticated live request",
            ));
        }
        let call = request.tool_call;
        let id = call.tool_call_id.to_string();

        let native_name = call
            .meta
            .as_ref()
            .and_then(|meta| meta.get("claudeCode"))
            .and_then(|value| value.get("toolName"))
            .and_then(Value::as_str)
            .or_else(|| self.observed_names.get(&id).map(String::as_str))
            .ok_or_else(|| {
                StreamError::other("ACP permission request has no canonical tool name")
            })?;
        let name = self
            .tools
            .get(native_name)
            .ok_or_else(|| {
                StreamError::other(format!("ACP requested an unconfigured tool: {native_name}"))
            })?
            .clone();
        if !self.seen_calls.insert(id.clone()) {
            return Err(StreamError::other(
                "ACP repeated a dispatched tool-call identifier",
            ));
        }
        let arguments = call
            .raw_input
            .and_then(|input| input.as_object().cloned())
            .ok_or_else(|| StreamError::other("ACP tool arguments must be a JSON object"))?;
        let option = request
            .options
            .into_iter()
            .find(|option| option.kind == PermissionOptionKind::AllowOnce)
            .ok_or_else(|| {
                StreamError::other("ACP did not offer one-call delegation to JP's MCP server")
            })?;
        self.pending_previews.shift_remove(&id);
        self.pending_tools.insert(id.clone());
        let index = self.next_index;
        self.next_index += 1;
        let events = vec![
            Event::Part {
                index,
                part: EventPart::ToolCall(ToolCallPart::Start {
                    id,
                    name,
                    decoding: None,
                }),
                metadata: Map::new(),
            },
            Event::Part {
                index,
                part: EventPart::ToolCall(ToolCallPart::ArgumentChunk(
                    Value::Object(arguments).to_string(),
                )),
                metadata: Map::new(),
            },
            Event::flush(index),
            Event::Finished(FinishReason::Completed),
        ];
        Ok((
            RequestPermissionResponse {
                outcome: RequestPermissionOutcome::Selected {
                    option_id: option.option_id,
                },
            },
            events,
        ))
    }

    /// Tool arguments may be buffered by the provider before any delta arrives.
    /// Execution and Host interactions can also outlive the stream idle
    /// timeout.
    pub(super) fn has_tool_activity(&self) -> bool {
        !self.open_tool_blocks.is_empty() || !self.pending_tools.is_empty()
    }

    fn retire_previews(&mut self) -> Vec<Event> {
        self.open_tool_blocks.clear();
        self.pending_previews
            .drain(..)
            .map(|id| {
                trace!(tool_call_id = %id, "Removing abandoned ACP pending-tool display");
                Event::ToolCallPendingEnd { id }
            })
            .collect()
    }

    /// Take the `server_error` reported for this turn as a transient
    /// [`StreamError`].
    pub(super) fn take_server_error(&mut self) -> Option<StreamError> {
        self.server_error.take().map(StreamError::transient)
    }

    pub(super) fn usage_snapshot(&self) -> Value {
        self.session
            .as_ref()
            .map_or(Value::Null, |id| self.usage.snapshot(&id.0))
    }

    pub(super) fn observe(&mut self, notification: SessionNotification) {
        if !self.live || self.session.as_ref() != Some(&notification.session_id) {
            return;
        }
        let (id, meta) = match notification.update {
            SessionUpdate::ToolCall(call) => (call.tool_call_id.to_string(), call.meta),
            SessionUpdate::ToolCallUpdate(update) => {
                let id = update.tool_call_id.to_string();
                if matches!(
                    update.status,
                    Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                ) {
                    self.pending_tools.remove(&id);
                }
                (id, update.meta)
            }
            SessionUpdate::Other => return,
        };
        if let Some(name) = meta
            .as_ref()
            .and_then(|meta| meta.get("claudeCode"))
            .and_then(|value| value.get("toolName"))
            .and_then(Value::as_str)
        {
            self.observed_names.insert(id, name.to_owned());
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep SDK message variants and their state updates in one dispatch point"
    )]
    pub(super) fn sdk(&mut self, notification: SdkNotification) -> Result<Vec<Event>, StreamError> {
        // The only record JP keeps of this boundary. Every SDK message passes
        // through here, including the ones that decide how a turn ends and
        // never reach the stream-event translator that traces content.
        //
        // This is the message as JP understood it, not the bytes that arrived:
        // anything the typed form does not model is already gone by this point,
        // and an unrecognised message reads as `{"type":"other"}`.
        trace!(
            sdk = serde_json::to_string(&notification.message).unwrap_or_default(),
            live = self.live,
            "Received Claude Code SDK message."
        );
        if !self.live || self.session.as_ref() != Some(&notification.session_id) {
            return Ok(vec![]);
        }
        match notification.message {
            SdkMessage::RateLimitEvent { rate_limit_info } => {
                debug!(?rate_limit_info, "Claude Code rate limit event");
                match rate_limit_info.rejection() {
                    Some(error) => Err(error),
                    None => Ok(vec![]),
                }
            }
            SdkMessage::System { subtype, tools } if subtype == "init" => {
                let expected: HashSet<_> = self.tools.keys().map(String::as_str).collect();
                let actual: HashSet<_> = tools
                    .iter()
                    .map(String::as_str)
                    .filter(|name| !(self.structured && *name == "StructuredOutput"))
                    .collect();
                if actual != expected {
                    return Err(StreamError::other(
                        "Claude Code's actual tool inventory differs from JP's configured tools",
                    ));
                }
                self.inventory_checked = true;
                Ok(vec![])
            }
            SdkMessage::User { message } => {
                if let UserContent::Blocks(blocks) = message.content {
                    for block in blocks {
                        if let UserBlock::ToolResult {
                            tool_use_id,
                            content,
                        } = block
                        {
                            if content
                                .as_ref()
                                .is_some_and(ResultContent::is_file_reference)
                            {
                                return Err(StreamError::other(format!(
                                    "Claude Code replaced tool result {tool_use_id} with a file \
                                     reference; the ACP flow cannot preserve this result inline"
                                )));
                            }
                            self.pending_tools.remove(&tool_use_id);
                        }
                    }
                }
                Ok(vec![])
            }
            SdkMessage::Assistant {
                message,
                error,
                parent_tool_use_id: None,
            } => {
                if let Some(error) = error {
                    let detail = message
                        .content
                        .iter()
                        .filter_map(|block| match block {
                            MessageContent::Text(text) => Some(text.text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if error == "rate_limit" {
                        debug!(
                            detail,
                            "Claude Code reported a rate limit; waiting for its usage window"
                        );
                        self.rate_limit_error = Some(format!("Claude Code rate_limit: {detail}"));
                        return Ok(vec![]);
                    }
                    if error == "server_error" {
                        self.server_error = Some(format!("Claude Code {error}: {detail}"));
                        return Ok(vec![]);
                    }
                    let rejection = match error.as_str() {
                        "max_output_tokens" => {
                            return Err(StreamError::new(
                                StreamErrorKind::MaxOutputTokens,
                                format!("Claude Code exhausted its output-token limit: {detail}"),
                            )
                            .with_hint(
                                "Configure assistant.model.parameters.max_tokens to override the \
                                 runtime output limit.",
                            ));
                        }
                        "model_not_found" => Error::ModelUnavailable {
                            model: self.model.clone(),
                            detail,
                        },
                        "invalid_request" => Error::RequestRejected {
                            model: self.model.clone(),
                            detail,
                        },
                        _ => {
                            return Err(StreamError::other(format!(
                                "Claude Code {error}: {detail}"
                            )));
                        }
                    };
                    let kind = match &rejection {
                        Error::ModelUnavailable { .. } => StreamErrorKind::UnknownModel,
                        Error::RequestRejected { detail, .. }
                            if looks_like_context_window_error(detail) =>
                        {
                            StreamErrorKind::ContextWindowExceeded
                        }
                        _ => StreamErrorKind::Other,
                    };
                    return Err(
                        StreamError::new(kind, rejection.to_string()).with_source(rejection)
                    );
                }
                self.rate_limit_error = None;
                self.server_error = None;
                let new = self.usage.observe(&message);
                Ok(match (new, &message.model, &message.usage) {
                    (true, Some(model), Some(usage)) => self.check_cache(model, usage),
                    _ => vec![],
                })
            }
            SdkMessage::StreamEvent {
                event,
                parent_tool_use_id: None,
            } => {
                self.partial_messages_seen = true;
                self.stream_event(event)
            }
            SdkMessage::Result {
                usage,
                model_usage,
                total_cost_usd,
                subtype,
                is_error,
                errors,
                structured_output,
                stop_reason,
                refusal,
            } => {
                self.usage.set_runtime(RuntimeUsage {
                    usage,
                    model_usage,
                    estimated_cost_usd: total_cost_usd,
                });
                let mut events = self.retire_previews();
                let finish = if stop_reason.as_deref() == Some("refusal") {
                    FinishReason::Refused {
                        category: refusal
                            .as_ref()
                            .and_then(|r| r.get("category"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        explanation: refusal
                            .as_ref()
                            .and_then(|r| r.get("explanation"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    }
                } else if stop_reason.as_deref() == Some("max_tokens") {
                    FinishReason::MaxTokens
                } else if stop_reason.as_deref() == Some(SCHEMA_ENFORCEMENT_FAILED) {
                    return Err(schema_enforcement_error());
                } else if is_error || subtype != "success" {
                    if let Some(detail) = self.rate_limit_error.take() {
                        return Err(StreamError::other(detail));
                    }
                    // Claude Code aborted the turn after the API failed
                    // mid-response; the same request can succeed once the
                    // connection or the server recovers.
                    if let Some(error) = self.take_server_error() {
                        return Err(error);
                    }
                    let detail = errors.join("\n");
                    return Err(StreamError::other(if detail.is_empty() {
                        format!("Claude Code request failed: {subtype}")
                    } else {
                        format!("Claude Code request failed ({subtype}): {detail}")
                    }));
                } else {
                    if !self.inventory_checked {
                        return Err(StreamError::other(
                            "Claude Code did not report its tool inventory",
                        ));
                    }
                    if !self.partial_messages_seen {
                        return Err(StreamError::other(
                            "Claude Code streamed no partial messages; JP cannot read a response \
                             without them",
                        ));
                    }
                    if self.structured {
                        // Claude Code validates structured output through its
                        // `StructuredOutput` tool and, after exhausting its own
                        // retries, ends the turn as a success with no
                        // `structured_output` payload. Sending the request
                        // again would repeat all of those attempts.
                        let data = structured_output.ok_or_else(|| {
                            StreamError::new(
                                StreamErrorKind::UnusableResponse { retryable: false },
                                "Claude Code returned no structured output",
                            )
                        })?;
                        events.push(Event::Part {
                            index: self.next_index,
                            part: EventPart::Structured(data.to_string()),
                            metadata: Map::new(),
                        });
                        events.push(Event::flush(self.next_index));
                        self.next_index += 1;
                    }
                    FinishReason::Completed
                };
                events.push(Event::Finished(finish));
                self.final_events = Some(events);
                Ok(vec![])
            }
            _ => Ok(vec![]),
        }
    }

    /// Return a notice if this request's cache read dropped below what the
    /// previous request cached (see [`CacheContinuity`]).
    fn check_cache(&mut self, model: &str, usage: &Usage) -> Vec<Event> {
        self.cache
            .check(model, usage, Instant::now())
            .map(Event::Notice)
            .into_iter()
            .collect()
    }

    fn stream_event(&mut self, event: MessagesStreamEvent) -> Result<Vec<Event>, StreamError> {
        let mut events = Vec::new();
        if let MessagesStreamEvent::ContentBlockStop { index } = &event
            && self.open_tool_blocks.remove(index)
        {
            trace!(index, "Finished receiving ACP tool arguments");
        }
        match &event {
            MessagesStreamEvent::MessageStart { message, usage } => {
                // A replacement response cannot leave the previous attempt's
                // uncommitted tool identities on the Host's preparing row.
                events.extend(self.retire_previews());
                self.index_base = self.next_index;
                self.current_message = Some(MessageIdentity {
                    id: message.id.clone(),
                    model: message.model.clone(),
                });
                if let Some(usage) = message.usage.as_ref().or(usage.as_ref())
                    && self.usage.observe_usage(&message.id, &message.model, usage)
                {
                    events.extend(self.check_cache(&message.model, usage));
                }
            }
            MessagesStreamEvent::MessageDelta { delta, usage, .. } => {
                if let (Some(message), Some(usage)) = (&self.current_message, usage) {
                    self.usage.observe_usage(&message.id, &message.model, usage);
                }
                if matches!(
                    delta.stop_reason.as_deref(),
                    Some("max_tokens" | "refusal" | SCHEMA_ENFORCEMENT_FAILED)
                ) {
                    events.extend(self.retire_previews());
                }
            }
            MessagesStreamEvent::MessageStop => {
                self.current_message = None;
                self.index_base = self.next_index;
                self.ignored.clear();
                self.open_tool_blocks.clear();
                return Ok(vec![]);
            }
            MessagesStreamEvent::ContentBlockStart {
                index,
                content_block,
            } => {
                self.next_index = self.next_index.max(self.index_base + index + 1);
                // The requested model declined and Claude Code is handing the
                // response to a fallback model. End the request as a refusal
                // and ignore any output from the fallback model.
                if let MessageContent::Fallback(fallback) = content_block {
                    events.extend(self.retire_previews());
                    events.push(Event::Finished(fallback_refusal(fallback)));
                    self.live = false;
                    self.stopped = true;
                    return Ok(events);
                }
                if let MessageContent::ToolUse(call) = content_block {
                    self.open_tool_blocks.insert(*index);
                    trace!(index, tool_call_id = %call.id, "Receiving ACP tool arguments");
                    // SDK observations can arrive after delegation; they must
                    // not reopen a call's completed preparing row.
                    if let Some(name) = self.tools.get(&call.name)
                        && !self.seen_calls.contains(&call.id)
                        && self.pending_previews.insert(call.id.clone())
                    {
                        events.push(Event::ToolCallPending {
                            id: call.id.clone(),
                            name: name.clone(),
                        });
                    }
                }
                if matches!(content_block, MessageContent::ToolUse(_))
                    || (self.structured && matches!(content_block, MessageContent::Text(_)))
                {
                    self.ignored.insert(*index);
                    return Ok(events);
                }
            }
            MessagesStreamEvent::ContentBlockDelta { index, .. }
            | MessagesStreamEvent::ContentBlockStop { index }
                if self.ignored.contains(index) =>
            {
                return Ok(vec![]);
            }
            _ => {}
        }
        let is_message_delta = matches!(event, MessagesStreamEvent::MessageDelta { .. });
        let mapped = map_event(event, false);
        // `message_delta` only reports the stop reason, which this route reads
        // from Claude Code's final `result` message instead.
        if is_message_delta {
            return Ok(events);
        }
        for event in mapped {
            let mut event = event?;
            match &mut event {
                Event::Part { index, .. } | Event::Flush { index, .. } => *index += self.index_base,
                Event::Finished(_) => continue,
                _ => {}
            }
            events.push(event);
        }
        Ok(events)
    }
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
