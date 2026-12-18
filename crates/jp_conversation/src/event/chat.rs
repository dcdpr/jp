//! See [`ChatRequest`].

use std::{fmt, ops};

use jp_content::Resource;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};

/// Key in the block metadata ([`Resource::metadata`]) of a resource attached to
/// a [`ChatRequest`], listing the attachment declarations the resource was
/// resolved for.
///
/// The value is an array of declaration URLs in their canonical form.
/// A declared attachment with a URL listed here is not resolved again until it
/// is attached explicitly.
pub const ATTACHMENTS_META_KEY: &str = "computer.jp/attachments";

/// A chat request event - the user's query or message.
///
/// This represents the user's side of a conversation turn.
///
/// # Stored format
///
/// A request without resources stores `content` as a string.
/// A request with resources stores `content` as an array of MCP content blocks:
/// one `text` block holding the message, then one `resource` block per
/// resource.
///
/// ```json
/// {
///   "content": [
///     { "type": "text", "text": "Review this file." },
///     {
///       "type": "resource",
///       "resource": { "uri": "file:///src/main.rs", "name": "src/main.rs", "text": "fn main() {}" },
///       "_meta": { "computer.jp/attachments": ["file:///src/main.rs"] }
///     }
///   ]
/// }
/// ```
///
/// An array in any other layout fails to deserialize.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatRequest {
    /// The user's query or message content.
    pub content: String,

    /// Optional JSON schema constraining the assistant's response format.
    ///
    /// When present, providers set their native structured output configuration
    /// and the assistant's response is emitted as `ChatResponse::Structured`
    /// instead of `ChatResponse::Message`.
    pub schema: Option<Map<String, Value>>,

    /// Resources attached to this message.
    ///
    /// Each resource is a snapshot of its content at the time this request was
    /// created, and providers deliver it as part of this request's message.
    /// A resource resolved for a declared attachment lists that declaration
    /// under [`ATTACHMENTS_META_KEY`] (see [`Self::attach`]).
    pub resources: Vec<Resource>,

    /// Display name of whoever authored this request.
    ///
    /// Captured at event-creation time from `user.name` so that conversations
    /// resumed by different teammates retain accurate per-turn attribution.
    /// This is purely cosmetic — providers do not see this field.
    ///
    /// `None` for events created before this field was introduced and for
    /// requests authored without a configured user name.
    pub author: Option<String>,
}

impl ChatRequest {
    /// Attach `resource` to this request as resolved for the attachment
    /// declaration `declaration`.
    ///
    /// If this request already holds a resource with the same URI, the existing
    /// snapshot is kept and `declaration` is appended to its metadata.
    /// Two declarations resolving to the same resource produce a single
    /// snapshot listing both.
    pub fn attach(&mut self, declaration: &str, mut resource: Resource) {
        if let Some(recorded) = self.resources.iter_mut().find(|r| r.uri == resource.uri) {
            list_declaration(recorded, declaration);
            return;
        }

        list_declaration(&mut resource, declaration);
        self.resources.push(resource);
    }

    /// The attachment declarations this request's resources were resolved for,
    /// as listed under [`ATTACHMENTS_META_KEY`].
    pub fn attached_declarations(&self) -> impl Iterator<Item = &str> {
        self.resources
            .iter()
            .filter_map(|resource| resource.metadata.as_ref()?.get(ATTACHMENTS_META_KEY))
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_str)
    }
}

/// Add `declaration` to the declarations `resource` lists under
/// [`ATTACHMENTS_META_KEY`], unless it is already listed.
fn list_declaration(resource: &mut Resource, declaration: &str) {
    let declarations = resource
        .metadata
        .get_or_insert_with(Map::new)
        .entry(ATTACHMENTS_META_KEY)
        .or_insert_with(|| Value::Array(vec![]));

    if let Value::Array(declarations) = declarations
        && !declarations.iter().any(|v| v == declaration)
    {
        declarations.push(declaration.into());
    }
}

impl Serialize for ChatRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let content = if self.resources.is_empty() {
            ContentRef::Text(&self.content)
        } else {
            ContentRef::Blocks(
                std::iter::once(BlockRef::Text(TextBlockRef {
                    kind: TextBlockType::Text,
                    text: &self.content,
                }))
                .chain(self.resources.iter().map(BlockRef::Resource))
                .collect(),
            )
        };

        StoredRef {
            content,
            schema: self.schema.as_ref(),
            author: self.author.as_deref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ChatRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Stored {
            content,
            schema,
            author,
        } = Stored::deserialize(deserializer)?;

        let (content, resources) = match content {
            Value::String(content) => (content, vec![]),
            Value::Array(blocks) => parse_blocks(blocks).map_err(D::Error::custom)?,
            other => {
                return Err(D::Error::custom(format!(
                    "chat request `content` must be a string or an array of content blocks, got {}",
                    json_type(&other)
                )));
            }
        };

        Ok(Self {
            content,
            schema,
            resources,
            author,
        })
    }
}

/// Read the array form of `content`: one `text` block, then `resource` blocks.
fn parse_blocks(blocks: Vec<Value>) -> Result<(String, Vec<Resource>), String> {
    let mut blocks = blocks.into_iter();

    let text = blocks
        .next()
        .ok_or("chat request `content` array is empty; expected a `text` block first")?;
    let TextBlock {
        kind: TextBlockType::Text,
        text,
    } = serde_json::from_value(text)
        .map_err(|error| format!("chat request `content[0]` must be a `text` block: {error}"))?;

    let resources = blocks
        .enumerate()
        .map(|(index, block)| {
            serde_json::from_value(block).map_err(|error| {
                format!(
                    "chat request `content[{}]` must be a `resource` block: {error}",
                    index + 1
                )
            })
        })
        .collect::<Result<_, _>>()?;

    Ok((text, resources))
}

/// The JSON type name of `value`, for error messages.
const fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Serialization helper for [`ChatRequest`].
#[derive(Serialize)]
struct StoredRef<'a> {
    /// Message text, or content blocks when resources are attached.
    content: ContentRef<'a>,
    /// See [`ChatRequest::schema`].
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<&'a Map<String, Value>>,
    /// See [`ChatRequest::author`].
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<&'a str>,
}

/// Stored forms of `ChatRequest::content`.
#[derive(Serialize)]
#[serde(untagged)]
enum ContentRef<'a> {
    /// Plain string form for requests without resources.
    Text(&'a str),
    /// Block array form: one `text` block followed by `resource` blocks.
    Blocks(Vec<BlockRef<'a>>),
}

/// Content block in the array form of `ChatRequest::content`.
#[derive(Serialize)]
#[serde(untagged)]
enum BlockRef<'a> {
    /// Message text block.
    Text(TextBlockRef<'a>),
    /// Attached resource block.
    Resource(&'a Resource),
}

/// Serialization helper for a `text` content block.
#[derive(Serialize)]
struct TextBlockRef<'a> {
    /// Block `type` tag.
    #[serde(rename = "type")]
    kind: TextBlockType,
    /// Message text.
    text: &'a str,
}

/// Deserialization helper for [`ChatRequest`]; extra event fields (`type`,
/// `timestamp`, `metadata`) are ignored.
#[derive(Deserialize)]
struct Stored {
    /// Plain string or array of content blocks.
    content: Value,
    /// See [`ChatRequest::schema`].
    #[serde(default)]
    schema: Option<Map<String, Value>>,
    /// See [`ChatRequest::author`].
    #[serde(default)]
    author: Option<String>,
}

/// Opening `text` block of the array form of `content`.
///
/// Unknown fields fail to deserialize so they are not silently dropped on
/// round-trip.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextBlock {
    /// Block `type` tag.
    #[serde(rename = "type")]
    kind: TextBlockType,
    /// Message text.
    text: String,
}

/// `type` tag of a `text` content block.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TextBlockType {
    /// `"text"`.
    Text,
}

impl From<String> for ChatRequest {
    fn from(content: String) -> Self {
        Self {
            content,
            ..Self::default()
        }
    }
}

impl From<&str> for ChatRequest {
    fn from(content: &str) -> Self {
        content.to_owned().into()
    }
}

impl fmt::Display for ChatRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.content.fmt(f)
    }
}

impl ops::Deref for ChatRequest {
    type Target = String;

    fn deref(&self) -> &Self::Target {
        &self.content
    }
}

impl ops::DerefMut for ChatRequest {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.content
    }
}

/// A chat response event - the assistant's response to a chat request.
///
/// Multiple `ChatResponse` events can be emitted for a single `ChatRequest`,
/// for example when the assistant first outputs reasoning, then the actual
/// response message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, rename_all = "snake_case")]
pub enum ChatResponse {
    /// A standard message response.
    Message {
        /// The message content.
        message: String,
    },

    /// Reasoning/thinking response that is not necessarily relevant to the
    /// final response.
    Reasoning {
        /// The reasoning content.
        reasoning: String,
    },

    /// Structured JSON response conforming to the schema from the preceding
    /// `ChatRequest`.
    Structured {
        /// The structured JSON value.
        ///
        /// After flush, this is the parsed JSON (object, array, etc.).
        /// During streaming, individual parts carry `Value::String` chunks that
        /// are concatenated by the `EventBuilder`.
        data: Value,
    },
}

impl ChatResponse {
    /// The content key each variant is stored under, one per variant.
    ///
    /// `ChatResponse` is untagged, so the key that is present selects the
    /// variant.
    /// A stored `chat_response` holding none of these keys was written by a
    /// newer build, and the conversation stream deserializer keeps it verbatim
    /// instead of failing the load.
    /// Adding a variant means adding its key here too;
    /// `every_variant_serializes_with_a_listed_content_key` catches a forgotten
    /// entry.
    pub(crate) const CONTENT_KEYS: &'static [&'static str] = &["message", "reasoning", "data"];

    /// Creates a new message response.
    #[must_use]
    pub fn message(content: impl Into<String>) -> Self {
        Self::Message {
            message: content.into(),
        }
    }

    /// Creates a new reasoning response.
    #[must_use]
    pub fn reasoning(content: impl Into<String>) -> Self {
        Self::Reasoning {
            reasoning: content.into(),
        }
    }

    /// Creates a new structured response.
    #[must_use]
    pub fn structured(data: impl Into<Value>) -> Self {
        Self::Structured { data: data.into() }
    }

    /// Returns `true` if the response is a message.
    #[must_use]
    pub const fn is_message(&self) -> bool {
        matches!(self, Self::Message { .. })
    }

    /// Returns `true` if the response is reasoning.
    #[must_use]
    pub const fn is_reasoning(&self) -> bool {
        matches!(self, Self::Reasoning { .. })
    }

    /// Returns `true` if the response is structured data.
    #[must_use]
    pub const fn is_structured(&self) -> bool {
        matches!(self, Self::Structured { .. })
    }

    /// Returns a reference to the message content, if applicable.
    #[must_use]
    pub const fn as_message(&self) -> Option<&str> {
        match self {
            Self::Message { message } => Some(message.as_str()),
            _ => None,
        }
    }

    /// Returns a reference to the structured JSON data, if applicable.
    #[must_use]
    pub const fn as_structured_data(&self) -> Option<&Value> {
        match self {
            Self::Structured { data } => Some(data),
            _ => None,
        }
    }

    /// Consumes the response and returns the structured JSON data, if
    /// applicable.
    #[must_use]
    pub fn into_structured_data(self) -> Option<Value> {
        match self {
            Self::Structured { data } => Some(data),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
