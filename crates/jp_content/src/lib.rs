//! Content types shared by tool results, the conversation stream, and
//! attachments.
//!
//! A [`Resource`] is a piece of content brought in from outside a conversation:
//! a file, a web page, the output of a command.
//! [`ImageContent`] and [`ResourceLink`] are the other content shapes a tool
//! can return, and [`Annotations`] is the metadata any of them can carry.
//!
//! The types follow MCP's content model as a compatible superset.
//! Every type can be built from MCP fields alone; every field JP adds is
//! optional.
//! MCP fields that JP does not act on are preserved as data.

mod resource;

pub use resource::{Resource, ResourceContent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// An image block, retaining its encoded bytes, media type, and metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageContent {
    /// Base64-encoded data as supplied by the tool.
    pub data: String,
    /// Media type of the encoded data.
    pub mime_type: String,
    /// Audience, priority, and modification time.
    pub annotations: Option<Annotations>,
    /// Opaque protocol metadata.
    pub metadata: Option<Map<String, Value>>,
}

/// An MCP resource reference without embedded content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLink {
    /// URI identifying the resource.
    pub uri: String,
    /// Machine-readable resource name.
    pub name: String,
    /// Display title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Human-readable description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Resource media type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Declared resource size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// Resource icons and their presentation hints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icons: Option<Vec<ResourceIcon>>,
    /// Audience, priority, and modification time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Annotations>,
    /// Opaque protocol metadata.
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
}

/// An icon supplied with a resource reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceIcon {
    /// URI of the icon, including data URIs.
    pub src: String,
    /// Icon media type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Declared image dimensions, using MCP's size notation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sizes: Option<Vec<String>>,
    /// Background theme for which the icon is intended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<IconTheme>,
}

/// Background theme of a resource icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconTheme {
    Light,
    Dark,
}

/// MCP annotations on a block or resource.
///
/// Preserved when forwarding content; nothing in JP reads these fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    /// Who the content is meant for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<Vec<Role>>,

    /// How important the content is, from `0.0` to `1.0`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<f64>,

    /// When the content last changed, as an ISO 8601 timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

/// Conversation role in MCP annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}
