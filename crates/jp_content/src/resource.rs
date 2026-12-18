//! See [`Resource`].

use std::borrow::Cow;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};

use crate::Annotations;

/// A resource, identified by URI and carrying its content.
///
/// Embedded resource content and its protocol metadata remain separate from
/// optional presentation information.
///
/// A resource serializes as an MCP `resource` content block:
///
/// ```json
/// {
///   "type": "resource",
///   "resource": {
///     "uri": "file:///src/main.rs",
///     "name": "src/main.rs",
///     "text": "fn main() {}"
///   }
/// }
/// ```
///
/// `name`, `title`, `description`, and `formatted` are keys of the inner
/// `resource` object, and every optional key is omitted when unset.
/// Binary content is written as a base64 `blob` and read back as
/// [`ResourceContent::Blob`].
/// Deserialization fails on unknown fields, invalid base64 in `blob`, or a
/// resource with both `text` and `blob` or neither.
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    /// The URI identifying this resource.
    pub uri: String,

    /// The resource's content.
    pub content: ResourceContent,

    /// The content's media type, such as `text/rust` or `image/png`.
    pub mime_type: Option<String>,

    /// MCP annotations, carried but not acted on.
    pub annotations: Option<Annotations>,

    /// A short name for the resource.
    pub name: Option<String>,

    /// A human-readable title, falling back to `name` and then `uri`.
    pub title: Option<String>,

    /// Human-readable description of the resource.
    pub description: Option<String>,

    /// Content already formatted for the model.
    ///
    /// Available to rendering consumers; raw-content projections omit it.
    pub formatted: Option<String>,

    /// Opaque metadata on the enclosing content block.
    pub metadata: Option<Map<String, Value>>,

    /// Opaque metadata on the embedded resource itself.
    pub content_metadata: Option<Map<String, Value>>,
}

impl Resource {
    /// A text resource with no metadata beyond its URI.
    #[must_use]
    pub fn text(uri: impl Into<String>, text: impl Into<String>) -> Self {
        Self::new(uri, ResourceContent::Text(text.into()))
    }

    /// A binary resource holding `data` of the given media type.
    #[must_use]
    pub fn blob(uri: impl Into<String>, data: Vec<u8>, mime_type: impl Into<String>) -> Self {
        Self {
            mime_type: Some(mime_type.into()),
            ..Self::new(uri, ResourceContent::Blob(data))
        }
    }

    fn new(uri: impl Into<String>, content: ResourceContent) -> Self {
        Self {
            uri: uri.into(),
            content,
            mime_type: None,
            annotations: None,
            name: None,
            title: None,
            description: None,
            formatted: None,
            metadata: None,
            content_metadata: None,
        }
    }

    /// Set the resource's short name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Set the resource's description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Display name for the resource: `name` if set, otherwise `uri`.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.uri)
    }
}

/// A resource's content, matching MCP's text-or-blob model.
#[derive(Debug, Clone, PartialEq)]
pub enum ResourceContent {
    /// UTF-8 text.
    Text(String),

    /// Bytes, such as an image or a PDF.
    Blob(Vec<u8>),

    /// Base64 data received from MCP, retained without rewriting its encoding.
    EncodedBlob(String),
}

impl ResourceContent {
    /// The text content, or `None` for binary content.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Blob(_) | Self::EncodedBlob(_) => None,
        }
    }

    /// The binary content as standard base64, or `None` for text content.
    #[must_use]
    pub fn to_base64(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Text(_) => None,
            Self::Blob(bytes) => Some(Cow::Owned(STANDARD.encode(bytes))),
            Self::EncodedBlob(encoded) => Some(Cow::Borrowed(encoded)),
        }
    }
}

impl Serialize for Resource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        BlockRef {
            kind: BlockType::Resource,
            resource: ContentsRef {
                uri: &self.uri,
                name: self.name.as_deref(),
                title: self.title.as_deref(),
                description: self.description.as_deref(),
                mime_type: self.mime_type.as_deref(),
                text: self.content.as_text(),
                blob: self.content.to_base64(),
                formatted: self.formatted.as_deref(),
                metadata: self.content_metadata.as_ref(),
            },
            annotations: self.annotations.as_ref(),
            metadata: self.metadata.as_ref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Resource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Block {
            kind: BlockType::Resource,
            resource,
            annotations,
            metadata,
        } = Block::deserialize(deserializer)?;

        let content = match (resource.text, resource.blob) {
            (Some(text), None) => ResourceContent::Text(text),
            (None, Some(blob)) => {
                ResourceContent::Blob(STANDARD.decode(blob).map_err(|error| {
                    D::Error::custom(format!("resource `blob` is not base64: {error}"))
                })?)
            }
            (Some(_), Some(_)) => {
                return Err(D::Error::custom(
                    "resource holds both `text` and `blob`; expected one of them",
                ));
            }
            (None, None) => {
                return Err(D::Error::custom("resource holds neither `text` nor `blob`"));
            }
        };

        Ok(Self {
            uri: resource.uri,
            content,
            mime_type: resource.mime_type,
            annotations,
            name: resource.name,
            title: resource.title,
            description: resource.description,
            formatted: resource.formatted,
            metadata,
            content_metadata: resource.metadata,
        })
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BlockType {
    Resource,
}

#[derive(Serialize)]
struct BlockRef<'a> {
    #[serde(rename = "type")]
    kind: BlockType,
    resource: ContentsRef<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations: Option<&'a Annotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    metadata: Option<&'a Map<String, Value>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContentsRef<'a> {
    uri: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blob: Option<Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    formatted: Option<&'a str>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    metadata: Option<&'a Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Block {
    #[serde(rename = "type")]
    kind: BlockType,
    resource: Contents,
    #[serde(default)]
    annotations: Option<Annotations>,
    #[serde(default, rename = "_meta")]
    metadata: Option<Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Contents {
    uri: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    blob: Option<String>,
    #[serde(default)]
    formatted: Option<String>,
    #[serde(default, rename = "_meta")]
    metadata: Option<Map<String, Value>>,
}

#[cfg(test)]
#[path = "resource_tests.rs"]
mod tests;
