//! Anthropic content blocks for a chat request and the resources attached to
//! it.

use async_anthropic::types;
use jp_content::{Resource, ResourceContent};
use jp_conversation::event::ChatRequest;
use tracing::warn;

use super::to_anthropic_image_media_type;

/// Build the content blocks of the user message for `request`.
///
/// Emits one `document` block per attached resource (see [`document_blocks`])
/// followed by the message text block.
/// Omits the text block when `request.content` is empty; returns an empty `Vec`
/// when there are neither resources nor text.
pub(super) fn request_blocks(request: ChatRequest) -> Vec<types::MessageContent> {
    let mut blocks = document_blocks(request.resources);
    if !request.content.is_empty() {
        blocks.push(types::MessageContent::Text(request.content.into()));
    }

    blocks
}

/// Convert the resources attached to one chat request into `document` blocks,
/// in order.
///
/// Each block is titled with the resource's `name` (or its URI when `name` is
/// unset) and carries the resource's description as its context.
/// A text resource is a plain-text document, a PDF is a base64 document, and an
/// image is a document holding one image block.
/// A binary resource of any other type, or without a MIME type, is skipped with
/// a warning.
fn document_blocks(resources: Vec<Resource>) -> Vec<types::MessageContent> {
    resources.into_iter().filter_map(document_block).collect()
}

fn document_block(resource: Resource) -> Option<types::MessageContent> {
    let title = resource.display_name().to_owned();
    let Resource {
        content,
        mime_type,
        description,
        ..
    } = resource;

    let source = match content {
        ResourceContent::Text(data) => types::DocumentSource::Text {
            media_type: types::PlainTextMediaType::default(),
            data,
        },
        binary => binary_source(&binary, mime_type.as_deref().unwrap_or_default(), &title)?,
    };

    Some(types::MessageContent::Document(types::Document {
        source,
        title: Some(title),
        context: description,
        citations: None,
        cache_control: None,
    }))
}

/// Build the document source for binary `content` of type `media_type`.
///
/// Returns `None`, after logging a warning naming `name`, when Anthropic does
/// not accept a document of that media type.
fn binary_source(
    content: &ResourceContent,
    media_type: &str,
    name: &str,
) -> Option<types::DocumentSource> {
    let data = content.to_base64()?.into_owned();

    if media_type == "application/pdf" {
        return Some(types::DocumentSource::Base64 {
            data,
            media_type: types::PdfMediaType::default(),
        });
    }

    if let Some(media_type) = to_anthropic_image_media_type(media_type) {
        return Some(types::DocumentSource::Content {
            content: types::DocumentSourceContent::Blocks(vec![
                types::ContentBlockSourceContent::Image {
                    source: types::ImageSource::Base64 { data, media_type },
                    cache_control: None,
                },
            ]),
        });
    }

    warn!(
        source = %name,
        media_type,
        "Unsupported binary attachment media type for Anthropic, skipping."
    );

    None
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
