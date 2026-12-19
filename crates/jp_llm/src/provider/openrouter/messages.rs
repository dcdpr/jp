//! Converting a conversation thread into OpenRouter request messages.

use jp_config::model::id::ModelIdConfig;
use jp_conversation::{
    ConversationEvent, ConversationStream,
    event::{ChatRequest, ChatResponse, EventKind},
    thread::{Thread, ThreadParts, text_attachments_to_xml},
};
use jp_openrouter::types::{
    chat::{CacheControl, Content, FilePayload, Message},
    request::RequestMessage,
    tool::{self, FunctionCall, ToolCall, ToolCallType},
};
use serde::Serialize;
use tracing::trace;

use crate::{Error, error::Result, provider::resources::binary_resources};

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub(super) struct RequestMessages(pub(super) Vec<RequestMessage>);

impl TryFrom<(&ModelIdConfig, Thread)> for RequestMessages {
    type Error = Error;

    fn try_from((model_id, thread): (&ModelIdConfig, Thread)) -> Result<Self> {
        let ThreadParts {
            system_parts,
            events,
        } = thread.into_parts();

        let mut messages = vec![];

        // Cache breakpoints on system parts:
        // - Always cache the first part (index 0)
        // - Cache the last part
        let mut system_content = vec![];
        let last_idx = system_parts.len().saturating_sub(1);

        for (i, text) in system_parts.into_iter().enumerate() {
            let cache = i == 0 || i == last_idx;
            system_content.push(Content::Text {
                text,
                cache_control: cache.then_some(CacheControl::Ephemeral),
            });
        }

        if !system_content.is_empty() {
            messages.push(Message::default().with_content(system_content).system());
        }

        messages.extend(convert_events(events)?);

        // Only Anthropic and Google models support explicit caching.
        if !model_id.name.starts_with("anthropic") && !model_id.name.starts_with("google") {
            trace!(
                slug = %model_id.name,
                "Model does not support caching directives, disabling cache."
            );
            for m in &mut messages {
                m.content_mut().iter_mut().for_each(Content::disable_cache);
            }
        }

        Ok(RequestMessages(messages))
    }
}

/// Converts conversation events into OpenRouter request messages.
///
/// Expects a pre-filtered stream (internal events already removed by
/// [`Thread::into_parts`]).
///
/// # Errors
///
/// Returns an error if the resources attached to a chat request cannot be
/// serialized (see [`user_message`]).
pub(super) fn convert_events(events: ConversationStream) -> Result<Vec<RequestMessage>> {
    let mut messages = vec![];
    for event in events {
        match event.event.kind {
            EventKind::ChatRequest(request) => messages.push(user_message(request)?),
            kind => messages.extend(convert_event_kind(kind)),
        }
    }

    Ok(coalesce_assistant_messages(messages))
}

/// Build the user message for a chat request and its attached resources.
///
/// A request without resources is a plain text message.
/// Otherwise the message holds, in order: the text resources as one XML
/// `<documents>` block, each binary resource preceded by a label naming it, and
/// the message text.
fn user_message(request: ChatRequest) -> Result<RequestMessage> {
    let ChatRequest {
        content, resources, ..
    } = request;

    if resources.is_empty() {
        return Ok(Message::default().with_text(content).user());
    }

    let mut blocks = vec![];

    // Text resources as XML to preserve source metadata.
    if let Some(xml) = text_attachments_to_xml(&resources)? {
        blocks.push(Content::Text {
            text: xml,
            cache_control: None,
        });
    }

    for resource in binary_resources(&resources) {
        blocks.push(Content::Text {
            text: format!("[Attached file: {}]", resource.name),
            cache_control: None,
        });

        if resource.is_image() {
            blocks.push(Content::image_data_uri(resource.data_url()));
        } else {
            // OpenRouter accepts arbitrary files via its file content
            // type. For models that don't support file input natively,
            // OpenRouter parses the file server-side.
            blocks.push(Content::File {
                file: FilePayload {
                    filename: resource.name.to_owned(),
                    file_data: resource.data_url(),
                },
            });
        }
    }

    if !content.is_empty() {
        blocks.push(Content::Text {
            text: content,
            cache_control: None,
        });
    }

    Ok(Message::default().with_content(blocks).user())
}

/// Converts the events of a response into OpenRouter request messages.
///
/// Attached resources on chat requests are not converted; use
/// [`convert_events`] for streams that may contain them.
pub(super) fn convert_conversation_events(events: Vec<ConversationEvent>) -> Vec<RequestMessage> {
    let messages = events
        .into_iter()
        .flat_map(|event| convert_event_kind(event.kind))
        .collect();

    coalesce_assistant_messages(messages)
}

/// Combine the separately stored parts of one assistant response.
///
/// Chat Completions requests require content and parallel tool calls from one
/// model response to share one assistant message.
/// Consecutive assistant messages can be interpreted as a trailing prefill by
/// Anthropic-compatible endpoints.
fn coalesce_assistant_messages(messages: Vec<RequestMessage>) -> Vec<RequestMessage> {
    messages
        .into_iter()
        .fold(Vec::new(), |mut messages, message| {
            match (messages.last_mut(), message) {
                (
                    Some(RequestMessage::Assistant(previous)),
                    RequestMessage::Assistant(mut next),
                ) => {
                    previous.content.append(&mut next.content);

                    if let Some(reasoning) = next.reasoning {
                        previous
                            .reasoning
                            .get_or_insert_default()
                            .push_str(&reasoning);
                    }

                    let first_index = previous.tool_calls.len();
                    previous
                        .tool_calls
                        .extend(next.tool_calls.into_iter().enumerate().map(
                            |(offset, mut tool_call)| {
                                tool_call.index = first_index + offset;
                                tool_call
                            },
                        ));
                }
                (_, message) => messages.push(message),
            }

            messages
        })
}

fn convert_event_kind(kind: EventKind) -> Vec<RequestMessage> {
    match kind {
        EventKind::ChatRequest(request) => {
            vec![Message::default().with_text(request.content).user()]
        }
        EventKind::ChatResponse(response) => match response {
            ChatResponse::Message { message } => {
                vec![Message::default().with_text(message).assistant()]
            }
            ChatResponse::Reasoning { reasoning, .. } => {
                vec![Message::default().with_reasoning(reasoning).assistant()]
            }
            ChatResponse::Structured { data } => {
                vec![Message::default().with_text(data.to_string()).assistant()]
            }
        },
        EventKind::ToolCallRequest(request) => {
            let message = Message {
                tool_calls: vec![ToolCall {
                    id: Some(request.id.clone()),
                    index: 0,
                    kind: ToolCallType::Function,
                    function: FunctionCall {
                        name: Some(request.name),
                        arguments: serde_json::to_string(&request.arguments).ok(),
                    },
                }],
                ..Default::default()
            };

            vec![message.assistant()]
        }
        EventKind::ToolCallResponse(response) => {
            let content = match response.result {
                Ok(content) => content,
                Err(error) => error,
            };

            vec![RequestMessage::Tool(tool::Message {
                tool_call_id: response.id,
                content,
                name: None,
            })]
        }
        // Internal events are filtered by into_parts(), but we still need
        // an exhaustive match.
        _ => vec![],
    }
}
