//! Responses API input content for a chat request and its attached resources.

use jp_conversation::{event::ChatRequest, thread::text_attachments_to_xml};
use openai_responses::types;
use tracing::warn;

use crate::{error::Result, provider::resources::binary_resources};

/// Build the content of the user message for a chat request.
///
/// A request without resources is plain text.
/// Otherwise the content is a list holding, in order: the text resources as one
/// XML `<documents>` block, each binary resource preceded by a label naming it,
/// and the message text.
/// An image is sent as an image item and a PDF as a file item.
/// Any other binary resource is skipped with a warning, and only its label is
/// sent.
///
/// # Errors
///
/// Returns an error if XML serialization fails.
pub(super) fn user_content(request: ChatRequest) -> Result<types::ContentInput> {
    let ChatRequest {
        content, resources, ..
    } = request;

    if resources.is_empty() {
        return Ok(types::ContentInput::Text(content));
    }

    let mut items = vec![];

    // Text resources as XML to preserve source metadata.
    if let Some(xml) = text_attachments_to_xml(&resources)? {
        items.push(text_item(xml));
    }

    for resource in binary_resources(&resources) {
        items.push(text_item(format!("[Attached file: {}]", resource.name)));

        if resource.is_image() {
            items.push(types::ContentItem::Image {
                detail: types::ImageDetail::Auto,
                file_id: None,
                image_url: Some(resource.data_url()),
                prompt_cache_breakpoint: None,
            });
        } else if resource.mime_type == "application/pdf" {
            items.push(types::ContentItem::File {
                file_data: Some(resource.data_url()),
                file_id: None,
                filename: Some(resource.name.to_owned()),
                prompt_cache_breakpoint: None,
            });
        } else {
            warn!(
                source = %resource.name,
                media_type = resource.mime_type,
                "Unsupported binary attachment media type for OpenAI, skipping."
            );
        }
    }

    if !content.is_empty() {
        items.push(text_item(content));
    }

    Ok(types::ContentInput::List(items))
}

fn text_item(text: String) -> types::ContentItem {
    types::ContentItem::Text {
        text,
        prompt_cache_breakpoint: None,
    }
}

#[cfg(test)]
#[path = "user_content_tests.rs"]
mod tests;
