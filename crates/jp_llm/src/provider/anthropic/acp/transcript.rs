//! Claude-native records derived from the current JP Thread.
//!
//! The Anthropic request builder owns role grouping, projection, attachment
//! conversion, and reasoning compatibility.
//! This encoder preserves that content and adds disposable native bookkeeping
//! without rewriting tool-call IDs.

use async_anthropic::types::{
    Effort, ExtendedThinking, JsonOutputFormat, Message, MessageContent, MessageContentList,
    MessageRole, System, SystemContent, ToolChoice,
};
use camino::Utf8Path;
use chrono::{DateTime, Utc};
use jp_config::{
    PartialAppConfig,
    model::{id::Name, parameters::ServiceTier},
};
use serde::Serialize;
use tracing::warn;
use uuid::Uuid;

use crate::{
    error::Result,
    model::ModelDetails,
    provider::{
        CONTINUE_MESSAGE,
        anthropic::{BetaFeatures, create_request, forced_tool_nudge},
    },
    query::ChatQuery,
};

/// Input for one isolated ACP session and its single pending prompt.
pub(super) struct PreparedRequest {
    pub system_prompt: String,
    pub history: Vec<Message>,
    /// Text blocks of the `session/prompt` request, in order.
    pub prompt: Vec<String>,
    pub model: Name,
    /// Explicit JP limit.
    /// Absence leaves the runtime's output limit unchanged.
    pub max_tokens: Option<u32>,
    pub thinking: Option<ExtendedThinking>,
    pub effort: Option<Effort>,
    pub schema: Option<JsonOutputFormat>,
}

impl PreparedRequest {
    pub(super) fn new(model: &ModelDetails, mut query: ChatQuery) -> Result<Self> {
        let config = query.thread.events.config()?;
        let parameters = &config.assistant.model.parameters;
        let max_tokens = parameters.max_tokens;
        for (parameter, configured) in [
            ("temperature", parameters.temperature.is_some()),
            ("top_p", parameters.top_p.is_some()),
            ("top_k", parameters.top_k.is_some()),
            ("stop_words", !parameters.stop_words.is_empty()),
            (
                "service_tier",
                parameters
                    .service_tier
                    .is_some_and(|tier| tier != ServiceTier::Off),
            ),
        ] {
            if configured {
                warn!(
                    parameter,
                    "Ignoring unsupported model parameter for the ACP subscription flow"
                );
            }
        }
        for parameter in parameters.other.keys() {
            warn!(
                parameter,
                "Ignoring unsupported model parameter for the ACP subscription flow"
            );
        }
        // API-tier validation must not reject a request whose tier is omitted
        // from the SDK options. This delta affects only the owned request view.
        if parameters
            .service_tier
            .is_some_and(|tier| tier != ServiceTier::Off)
        {
            let mut delta = PartialAppConfig::default();
            delta.assistant.model.parameters.service_tier = Some(ServiceTier::Off);
            query.thread.events.add_config_delta(delta);
        }
        let beta = BetaFeatures(
            query
                .thread
                .events
                .config()?
                .providers
                .llm
                .anthropic
                .beta_headers
                .clone(),
        );
        let (mut request, _, _) = create_request(model, query, true, &beta)?;
        let mut system = match request.system.take() {
            Some(System::String(text)) => vec![text],
            Some(System::Content(blocks)) => blocks
                .into_iter()
                .map(|block| {
                    let SystemContent::Text(text) = block;
                    text.text
                })
                .collect(),
            None => vec![],
        };
        // Claude Code takes no `tool_choice`, so a call the request still forces
        // is asked for in the system prompt, as a request with thinking active
        // already does.
        match request.tool_choice.take() {
            Some(ToolChoice::Any { .. }) => system.push(forced_tool_nudge(None)),
            Some(ToolChoice::Tool { name, .. }) => system.push(forced_tool_nudge(Some(&name))),
            Some(ToolChoice::None | ToolChoice::Auto { .. }) | None => {}
        }
        let system_prompt = system.join("\n\n");
        let prompt = take_pending_prompt(&mut request.messages);
        for message in &mut request.messages {
            for block in &mut message.content.0 {
                match block {
                    MessageContent::Text(text) => text.cache_control = None,
                    MessageContent::ToolUse(call) => {
                        call.name = tool_name(&call.name);
                        call.cache_control = None;
                    }
                    MessageContent::ToolResult(result) => result.cache_control = None,
                    MessageContent::Document(document) => document.cache_control = None,
                    MessageContent::Thinking(_) | MessageContent::RedactedThinking { .. } => {}
                }
            }
        }
        let (effort, schema) = request
            .output_config
            .map_or((None, None), |output| (output.effort, output.format));
        Ok(Self {
            system_prompt,
            history: request.messages,
            prompt,
            model: model.id.name.clone(),
            max_tokens,
            thinking: request.thinking,
            effort,
            schema,
        })
    }

    pub(super) fn records<'a>(
        &'a self,
        session: Uuid,
        cwd: &'a Utf8Path,
        timestamp: DateTime<Utc>,
    ) -> Vec<NativeRecord<'a>> {
        let mut parent = None;
        self.history
            .iter()
            .enumerate()
            .map(|(index, message)| {
                let uuid = Uuid::new_v5(&session, &index.to_le_bytes());
                let record = NativeRecord {
                    type_: message.role.clone(),
                    uuid,
                    parent_uuid: parent,
                    session_id: session,
                    cwd,
                    is_sidechain: false,
                    timestamp,
                    message: match message.role {
                        MessageRole::User => NativeMessage::User {
                            content: &message.content,
                        },
                        MessageRole::Assistant => NativeMessage::Assistant {
                            content: &message.content,
                            id: format!("msg_jp_{}", uuid.simple()),
                            type_: MessageType::Message,
                            model: &self.model,
                            stop_reason: if message
                                .content
                                .0
                                .iter()
                                .any(|block| matches!(block, MessageContent::ToolUse(_)))
                            {
                                StopReason::ToolUse
                            } else {
                                StopReason::EndTurn
                            },
                            stop_sequence: None,
                            usage: NativeUsage {
                                input_tokens: 0,
                                output_tokens: 0,
                            },
                        },
                    },
                };
                parent = Some(uuid);
                record
            })
            .collect()
    }
}

/// MCP name assigned by Claude Code to a tool advertised by the `jp` server.
pub(super) fn tool_name(name: &str) -> String {
    format!("mcp__jp__{name}")
}

/// Extract trailing user text blocks from `messages` for the `session/prompt`
/// request.
///
/// Pops every trailing text block across consecutive user messages, so the
/// transcript ends on an assistant message whenever the pending user messages
/// contain only text.
/// If a transcript ends in a user message, Claude Code inserts an assistant
/// message reading `"No response requested."` after it on load
/// (anthropics/claude-code#109781).
///
/// Tool results and document attachments stay in `messages`, so a transcript
/// ending in either still gets that inserted message.
/// Tool results have no `session/prompt` representation, and attachments stay
/// in the transcript as native `document` blocks with their title and context
/// in the cached prefix.
///
/// Returns `[CONTINUE_MESSAGE]` when no trailing user text block is present.
fn take_pending_prompt(messages: &mut Vec<Message>) -> Vec<String> {
    let mut prompt = Vec::new();
    while let Some(last) = messages.last_mut()
        && last.role == MessageRole::User
    {
        while let Some(block) = last.content.0.pop() {
            let MessageContent::Text(text) = block else {
                last.content.0.push(block);
                break;
            };
            prompt.push(text.text);
        }
        if !last.content.0.is_empty() {
            break;
        }
        messages.pop();
    }
    prompt.reverse();

    if prompt.is_empty() {
        prompt.push(CONTINUE_MESSAGE.to_owned());
    }
    prompt
}

/// A record in the qualified Claude Code JSONL format.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NativeRecord<'a> {
    #[serde(rename = "type")]
    pub type_: MessageRole,
    pub uuid: Uuid,
    pub parent_uuid: Option<Uuid>,
    pub session_id: Uuid,
    pub cwd: &'a Utf8Path,
    pub is_sidechain: bool,
    pub timestamp: DateTime<Utc>,
    pub message: NativeMessage<'a>,
}

/// Placeholder title written to every Claude Code session JP opens.
///
/// If a session has no title, the adapter generates one with a background Haiku
/// request billed to the subscription.
/// JP manages conversation titles itself and never reads the Claude Code
/// session title.
pub(super) const SESSION_TITLE: &str = "JP";

/// A `custom-title` record in the Claude Code JSONL transcript format.
///
/// This record is session metadata only; it carries no message and is not sent
/// to the model.
#[derive(Serialize)]
#[serde(tag = "type", rename = "custom-title", rename_all = "camelCase")]
pub(super) struct TitleRecord {
    pub custom_title: &'static str,
    pub session_id: Uuid,
}

impl TitleRecord {
    pub(super) fn new(session: Uuid) -> Self {
        Self {
            custom_title: SESSION_TITLE,
            session_id: session,
        }
    }
}

/// Model-visible content with bookkeeping restricted to assistant messages.
#[derive(Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub(super) enum NativeMessage<'a> {
    User {
        content: &'a MessageContentList,
    },
    Assistant {
        content: &'a MessageContentList,
        id: String,
        #[serde(rename = "type")]
        type_: MessageType,
        model: &'a Name,
        stop_reason: StopReason,
        stop_sequence: Option<String>,
        usage: NativeUsage,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MessageType {
    Message,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StopReason {
    EndTurn,
    ToolUse,
}

/// Native history bookkeeping, not a claim about previously billed usage.
#[derive(Serialize)]
pub(super) struct NativeUsage {
    input_tokens: u64,
    output_tokens: u64,
}

#[cfg(test)]
impl PreparedRequest {
    /// Everything JP prepared, as a recorded test snapshots it.
    ///
    /// Base64 data is replaced with its length: an attached image would
    /// otherwise fill the snapshot, and the file it comes from is a fixture
    /// that does not change between runs.
    pub(super) fn snapshot(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "model": self.model.to_string(),
            "system_prompt": self.system_prompt,
            "history": self.history,
            "prompt": self.prompt,
            "max_tokens": self.max_tokens,
            "thinking": self.thinking,
            "effort": self.effort,
            "schema": self.schema,
        });
        elide_base64(&mut value);
        value
    }
}

/// Replace the `data` of every base64 source with its length.
#[cfg(test)]
fn elide_base64(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            if fields.get("type").and_then(serde_json::Value::as_str) == Some("base64")
                && let Some(serde_json::Value::String(data)) = fields.get("data")
            {
                let elided = format!("<{} base64 characters>", data.len());
                fields.insert("data".to_owned(), elided.into());
            }
            fields.values_mut().for_each(elide_base64);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(elide_base64),
        _ => {}
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
