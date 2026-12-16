//! Event accumulation for the query stream pipeline.
//!
//! The [`EventBuilder`] accumulates streamed [`EventPart`] chunks from the LLM
//! into complete [`ConversationEvent`]s.
//! It uses index-based buffering where each index represents one logical event.
//!
//! # Event Model
//!
//! LLM providers stream events with an index:
//!
//! ```text
//! Part { index: 0, Reasoning("Let ") }
//! Part { index: 0, Reasoning("me think") }
//! Flush { index: 0 }  → Reasoning complete, pushed to stream
//!
//! Part { index: 1, Message("The ") }
//! Part { index: 1, Message("answer") }
//! Flush { index: 1 }  → Message complete, pushed to stream
//! ```
//!
//! # Key Properties
//!
//! - **Index-based grouping**: Parts with the same index are accumulated
//!   together
//! - **Flush boundary**: `Flush { index }` signals that all parts for that
//!   index are complete and should be merged into a single `ConversationEvent`
//! - **Order preservation**: Flush events arrive in index order
//! - **Tool calls may be multi-part**: Providers that stream tool calls
//!   incrementally (e.g. Anthropic) emit `ToolCallPart::Start` when the tool
//!   call begins, followed by `ToolCallPart::ArgumentChunk` events as JSON
//!   arrives.
//!   The Flush after the last chunk marks the tool call as complete.
//! - **Tool call arguments are checked on flush**: a tool call whose
//!   accumulated argument text is not a JSON object is returned as an
//!   [`InvalidToolCall`], never as a `ToolCallRequest`.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use jp_conversation::{
    ConversationEvent,
    event::{ChatResponse, ToolCallRequest},
};
use serde_json::{Map, Value};
use tracing::warn;

use crate::{
    decoding::SchemaDecoding,
    event::{Event, EventPart, ToolCallPart},
};

/// Extract the structured JSON payload from a completed list of stream events.
///
/// Structured output arrives as separate chunks; running the list through an
/// [`EventBuilder`] concatenates and parses them into a single value rather
/// than leaving a sequence of string fragments.
///
/// Returns `None` when the response carried no structured data.
#[must_use]
pub fn structured_data(events: Vec<Event>) -> Option<Value> {
    let mut builder = EventBuilder::new();
    let mut flushed = Vec::new();

    for event in events {
        match event {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                // A rejected tool call carries no structured payload.
                flushed.extend(builder.handle_flush(index, metadata).ok().flatten());
            }
            Event::Finished(_) => flushed.extend(builder.drain()),
            // Control and progress events carry no structured payload.
            Event::Patch(_)
            | Event::KeepAlive
            | Event::ToolCallPending { .. }
            | Event::ToolCallPendingEnd { .. }
            | Event::Notice(_) => {}
        }
    }

    flushed
        .into_iter()
        .filter_map(ConversationEvent::into_chat_response)
        .find_map(ChatResponse::into_structured_data)
}

/// Parse the JSON of a structured response, and decode it with `decoding`.
///
/// JSON that does not parse is kept as the string it arrived as.
fn structured_data_of(content: String, decoding: Option<&SchemaDecoding>) -> Value {
    match serde_json::from_str::<Value>(&content) {
        Ok(mut data) => {
            if let Some(decoding) = decoding {
                decoding.apply(&mut data);
            }
            data
        }
        Err(e) => {
            warn!("Failed to parse structured response JSON: {e}");
            Value::String(content)
        }
    }
}

/// A flushed tool call whose arguments are not a JSON object.
///
/// [`EventBuilder::handle_flush`] returns this error instead of a
/// [`ToolCallRequest`] when the accumulated argument text is truncated,
/// malformed, or not a JSON object, preventing the call from being treated as a
/// valid call with empty arguments.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("tool call `{name}` has invalid arguments: {reason}")]
pub struct InvalidToolCall {
    /// The provider's ID for the call; empty if the stream never carried one.
    pub id: String,

    /// The tool's name; empty if the stream never carried one.
    pub name: String,

    /// The argument text exactly as the provider streamed it.
    pub arguments_json: String,

    /// Why `arguments_json` was rejected.
    pub reason: InvalidArguments,

    /// Metadata accumulated from the call's `Part` and `Flush` events.
    pub metadata: Map<String, Value>,
}

/// Reason a tool call's argument text failed to parse as a JSON object.
///
/// `Truncated` and `Malformed` carry the `serde_json` error message (including
/// line and column).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidArguments {
    /// The input ended before the JSON value was complete (for example, when
    /// generation hit the output token limit mid-call).
    #[error("the arguments end before the JSON does ({0})")]
    Truncated(String),

    /// The input is not valid JSON.
    #[error("the arguments are not valid JSON ({0})")]
    Malformed(String),

    /// The input is valid JSON, but its root value is not an object.
    ///
    /// Carries a human-readable description of the JSON type (such as `"an
    /// array"` or `"null"`).
    #[error("the arguments are {0}, not a JSON object")]
    NotAnObject(&'static str),
}

/// Accumulates streamed events into complete [`ConversationEvent`]s.
pub struct EventBuilder {
    /// Index-based buffers for accumulating partial events.
    buffers: HashMap<usize, IndexBuffer>,

    /// Metadata accumulated from streaming parts, keyed by stream index.
    metadata: HashMap<usize, Map<String, Value>>,
}

impl EventBuilder {
    /// Creates a new empty event builder.
    #[must_use]
    pub fn new() -> Self {
        Self {
            buffers: HashMap::new(),
            metadata: HashMap::new(),
        }
    }

    /// Returns the partial assistant content accumulated in unflushed buffers,
    /// as [`ChatResponse`] variants in stream-index order.
    ///
    /// Each partial buffer is returned as its own [`ChatResponse`] variant so
    /// reasoning stays [`ChatResponse::Reasoning`] and message text stays
    /// [`ChatResponse::Message`].
    /// The provider's request builder decides how to serialize partial
    /// reasoning back to the model (Anthropic omits unsigned reasoning).
    ///
    /// Empty buffers are skipped.
    /// Tool-call and structured buffers are excluded: a partial tool call would
    /// orphan a `tool_use`, and partial structured JSON is not a usable resume
    /// point.
    #[must_use]
    pub fn peek_partial_events(&self) -> Vec<ChatResponse> {
        let mut indices: Vec<_> = self.buffers.keys().copied().collect();
        indices.sort_unstable();

        indices
            .into_iter()
            .filter_map(|index| match self.buffers.get(&index)? {
                IndexBuffer::Reasoning { content } if !content.is_empty() => {
                    Some(ChatResponse::Reasoning {
                        reasoning: content.clone(),
                    })
                }
                IndexBuffer::Message { content } if !content.is_empty() => {
                    Some(ChatResponse::Message {
                        message: content.clone(),
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// Handles a streaming chunk from the LLM.
    ///
    /// Accumulates the event content into the buffer for the given index.
    pub fn handle_part(&mut self, index: usize, part: EventPart, metadata: Map<String, Value>) {
        // Accumulate metadata from each part (e.g. thinking signatures).
        if !metadata.is_empty() {
            self.metadata.entry(index).or_default().extend(metadata);
        }

        match part {
            EventPart::Reasoning(reasoning) => match self.buffers.entry(index) {
                Entry::Occupied(mut e) => match e.get_mut().as_reasoning_mut() {
                    Some(content) => content.push_str(&reasoning),
                    None => warn_mismatch(e.get(), "Reasoning"),
                },
                Entry::Vacant(e) => {
                    e.insert(IndexBuffer::Reasoning { content: reasoning });
                }
            },
            EventPart::Message(message) => match self.buffers.entry(index) {
                Entry::Occupied(mut e) => match e.get_mut().as_message_mut() {
                    Some(content) => content.push_str(&message),
                    None => warn_mismatch(e.get(), "Message"),
                },
                Entry::Vacant(e) => {
                    e.insert(IndexBuffer::Message { content: message });
                }
            },
            EventPart::ToolCall(tool_call_part) => match self.buffers.entry(index) {
                Entry::Occupied(mut e) => e.get_mut().merge_tool_call_part(tool_call_part),
                Entry::Vacant(e) => {
                    let buffer = match tool_call_part {
                        ToolCallPart::Start { id, name, decoding } => IndexBuffer::ToolCall {
                            id,
                            name,
                            decoding,
                            arguments_json: String::new(),
                        },
                        ToolCallPart::ArgumentChunk(json) => IndexBuffer::ToolCall {
                            id: String::new(),
                            name: String::new(),
                            decoding: None,
                            arguments_json: json,
                        },
                    };
                    e.insert(buffer);
                }
            },
            EventPart::Structured { json, decoding } => self.push_structured(index, json, decoding),
        }
    }

    /// Append a chunk of structured response JSON to the buffer for `index`,
    /// keeping the first decoding a chunk carries.
    fn push_structured(
        &mut self,
        index: usize,
        json: String,
        decoding: Option<Arc<SchemaDecoding>>,
    ) {
        match self.buffers.entry(index) {
            Entry::Occupied(mut e) => match e.get_mut() {
                IndexBuffer::Structured {
                    content,
                    decoding: buffered,
                } => {
                    content.push_str(&json);
                    if buffered.is_none() {
                        *buffered = decoding;
                    }
                }
                other => warn_mismatch(other, "Structured"),
            },
            Entry::Vacant(e) => {
                e.insert(IndexBuffer::Structured {
                    content: json,
                    decoding,
                });
            }
        }
    }

    /// Flushes the buffer for the given index, producing a complete
    /// [`ConversationEvent`].
    ///
    /// Returns `Ok(None)` if the index had no buffered content (or was a
    /// whitespace-only message that was dropped).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidToolCall`] if the index buffered a tool call whose
    /// argument text is not a JSON object.
    /// The buffer is consumed either way: flushing the same index again returns
    /// `Ok(None)`.
    pub fn handle_flush(
        &mut self,
        index: usize,
        metadata: Map<String, Value>,
    ) -> Result<Option<ConversationEvent>, InvalidToolCall> {
        let Some(buffer) = self.buffers.remove(&index) else {
            return Ok(None);
        };

        let mut event = match buffer {
            IndexBuffer::Reasoning { content } => {
                ConversationEvent::now(ChatResponse::Reasoning { reasoning: content })
            }
            // A whitespace-only message carries nothing worth persisting.
            // Reasoning is kept even when empty, because the metadata attached
            // below can be the whole point of the event: a thinking signature
            // or a redacted-thinking payload that later requests need.
            IndexBuffer::Message { content } if content.trim().is_empty() => return Ok(None),
            IndexBuffer::Message { content } => {
                ConversationEvent::now(ChatResponse::Message { message: content })
            }
            IndexBuffer::ToolCall {
                id,
                name,
                arguments_json,
                decoding,
            } => {
                let mut arguments = match parse_arguments(&arguments_json) {
                    Ok(arguments) => arguments,
                    Err(reason) => {
                        return Err(InvalidToolCall {
                            id,
                            name,
                            arguments_json,
                            reason,
                            metadata: self.take_metadata(index, metadata),
                        });
                    }
                };
                if let Some(decoding) = decoding {
                    decoding.apply_object(&mut arguments);
                }
                ConversationEvent::now(ToolCallRequest {
                    id,
                    name,
                    arguments,
                })
            }
            IndexBuffer::Structured { content, decoding } => {
                ConversationEvent::now(ChatResponse::Structured {
                    data: structured_data_of(content, decoding.as_deref()),
                })
            }
        };

        event.metadata.extend(self.take_metadata(index, metadata));

        Ok(Some(event))
    }

    /// Removes and merges the metadata for `index` from accumulated `Part`
    /// events (such as `SignatureDelta` thinking signatures) and the `Flush`
    /// event itself.
    fn take_metadata(&mut self, index: usize, flush: Map<String, Value>) -> Map<String, Value> {
        let mut metadata = self.metadata.remove(&index).unwrap_or_default();
        metadata.extend(flush);
        metadata
    }

    /// Flushes all remaining buffers.
    ///
    /// This is used when the stream ends (e.g. on [`Event::Finished`]) to
    /// ensure any partially accumulated events are not silently dropped.
    ///
    /// Tool-call buffers are an exception: a normally-completed tool call
    /// always emits an explicit [`Event::Flush`] (e.g. Anthropic's
    /// `ContentBlockStop`).
    /// A buffer that only reaches drain is structurally incomplete — the
    /// stream ended before the block was closed.
    /// Persisting it would create an orphaned `tool_use` in the conversation,
    /// which providers reject on the next request because there's no matching
    /// `tool_result`.
    /// Drop these with a warning.
    ///
    /// [`Event::Finished`]: crate::event::Event::Finished
    /// [`Event::Flush`]: crate::event::Event::Flush
    #[expect(
        clippy::needless_collect,
        reason = "collect breaks the borrow on self.buffers"
    )]
    pub fn drain(&mut self) -> Vec<ConversationEvent> {
        let indices: Vec<usize> = self.buffers.keys().copied().collect();
        indices
            .into_iter()
            .filter_map(|index| {
                if let Some(IndexBuffer::ToolCall { id, name, .. }) = self.buffers.get(&index) {
                    warn!(
                        index,
                        id, name, "Dropping incomplete tool call buffer at stream end."
                    );
                    self.buffers.remove(&index);
                    self.metadata.remove(&index);
                    return None;
                }
                // Only a tool-call buffer can be rejected, and those were
                // dropped above.
                self.handle_flush(index, Map::new()).ok().flatten()
            })
            .collect()
    }

    /// Names of tool-call buffers that are still incomplete.
    ///
    /// These are the buffers [`drain`] discards when a stream ends
    /// mid-tool-call.
    /// Query this before draining to report what was lost.
    /// Names are sorted for deterministic output.
    ///
    /// Unnamed buffers are skipped.
    /// A malformed stream can open a tool-call buffer from an argument chunk
    /// that arrives before its `Start`, which leaves both the name and id
    /// empty; reporting `""` would render an empty tool name in the diagnostic,
    /// so those buffers are dropped here rather than surfaced.
    /// [`drain`] still logs them.
    ///
    /// [`drain`]: Self::drain
    #[must_use]
    pub fn incomplete_tool_calls(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .buffers
            .values()
            .filter_map(|buffer| match buffer {
                IndexBuffer::ToolCall { name, .. } if !name.is_empty() => Some(name.clone()),
                _ => None,
            })
            .collect();
        names.sort();
        names
    }

    /// Discard all buffered partial events without producing any
    /// [`ConversationEvent`]s.
    ///
    /// Used when a stream ends in a way that invalidates partial output (a
    /// refusal): the buffered content must be dropped rather than flushed.
    pub fn clear(&mut self) {
        self.buffers.clear();
        self.metadata.clear();
    }
}

impl Default for EventBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Buffer for accumulating partial events by type.
enum IndexBuffer {
    /// Accumulates reasoning content.
    Reasoning {
        /// The reasoning content accumulated so far.
        content: String,
    },
    /// Accumulates message content.
    Message {
        /// The message content accumulated so far.
        content: String,
    },
    /// Accumulates a tool call request (identity + argument JSON chunks).
    ToolCall {
        /// Tool call ID.
        /// First non-empty value wins.
        id: String,
        /// Tool name.
        /// First non-empty value wins.
        name: String,
        /// Raw JSON arguments accumulated from chunks.
        arguments_json: String,
        /// Decoding chosen by the first non-empty tool name.
        decoding: Option<Arc<SchemaDecoding>>,
    },
    /// Accumulates streamed JSON chunks for a structured response.
    ///
    /// During streaming, providers emit `EventPart::Structured` chunks.
    /// On flush, the concatenated string is parsed into a `Value` and decoded.
    /// If parsing fails, the raw string is preserved.
    Structured {
        /// The JSON string accumulated so far.
        content: String,
        /// Decoding carried by the first chunk that had one.
        decoding: Option<Arc<SchemaDecoding>>,
    },
}

impl IndexBuffer {
    /// Merges an incoming tool call part into this buffer.
    fn merge_tool_call_part(&mut self, part: ToolCallPart) {
        let Self::ToolCall {
            id,
            name,
            arguments_json,
            decoding,
        } = self
        else {
            warn!(
                buffer_type = self.as_str(),
                "Expected ToolCall buffer; ignoring merge."
            );
            return;
        };

        match part {
            ToolCallPart::Start {
                id: incoming_id,
                name: incoming_name,
                decoding: incoming_decoding,
            } => {
                if id.is_empty() && !incoming_id.is_empty() {
                    *id = incoming_id;
                }
                if name.is_empty() && !incoming_name.is_empty() {
                    *name = incoming_name;
                    *decoding = incoming_decoding;
                }
            }
            ToolCallPart::ArgumentChunk(json) => {
                arguments_json.push_str(&json);
            }
        }
    }

    /// Returns a mutable reference to the reasoning buffer content, if any.
    const fn as_reasoning_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Reasoning { content } => Some(content),
            _ => None,
        }
    }

    /// Returns a mutable reference to the message buffer content, if any.
    const fn as_message_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Message { content } => Some(content),
            _ => None,
        }
    }

    /// Returns the name of the buffer type.
    #[must_use]
    const fn as_str(&self) -> &str {
        match self {
            Self::Reasoning { .. } => "Reasoning",
            Self::Message { .. } => "Message",
            Self::ToolCall { .. } => "ToolCall",
            Self::Structured { .. } => "Structured",
        }
    }
}

/// Parses accumulated tool-call argument JSON into a key-value map.
///
/// Empty or whitespace-only input is treated as an empty argument map, since
/// providers omit `ArgumentChunk` events when a tool takes no arguments.
fn parse_arguments(json: &str) -> Result<Map<String, Value>, InvalidArguments> {
    if json.trim().is_empty() {
        return Ok(Map::new());
    }

    let kind = match serde_json::from_str(json) {
        Ok(Value::Object(arguments)) => return Ok(arguments),
        Ok(Value::Null) => "null",
        Ok(Value::Bool(_)) => "a boolean",
        Ok(Value::Number(_)) => "a number",
        Ok(Value::String(_)) => "a string",
        Ok(Value::Array(_)) => "an array",
        Err(error) if error.is_eof() => {
            return Err(InvalidArguments::Truncated(error.to_string()));
        }
        Err(error) => return Err(InvalidArguments::Malformed(error.to_string())),
    };

    Err(InvalidArguments::NotAnObject(kind))
}

/// Logs a warning when a part's type doesn't match the existing buffer.
fn warn_mismatch(buffer: &IndexBuffer, incoming: &str) {
    warn!(
        buffer_type = buffer.as_str(),
        incoming_type = incoming,
        "Mismatched event type for index; ignoring."
    );
}

#[cfg(test)]
#[path = "event_builder_tests.rs"]
mod tests;
