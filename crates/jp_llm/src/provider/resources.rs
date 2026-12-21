//! Rendering of the resources attached to a chat request, shared by the
//! providers that have no native document form.
//!
//! These providers deliver attached text as an XML `<documents>` block in the
//! request's user message, and attached binary content in a provider-specific
//! block next to it.

use std::borrow::Cow;

use jp_content::Resource;
use jp_conversation::thread::text_attachments_to_xml;
use tracing::warn;

use crate::error::Result;

/// Build the text of a user message from `content` and the text resources
/// attached to its chat request.
///
/// The text resources are serialized to an XML `<documents>` block (see
/// [`text_attachments_to_xml`]), which is followed by a blank line and
/// `content`.
/// Returns `content` unchanged when `resources` holds no text resource.
///
/// # Errors
///
/// Returns an error if XML serialization fails.
pub(crate) fn text_with_documents(content: String, resources: &[Resource]) -> Result<String> {
    let Some(documents) = text_attachments_to_xml(resources)? else {
        return Ok(content);
    };

    if content.is_empty() {
        return Ok(documents);
    }

    Ok(format!("{documents}\n\n{content}"))
}

/// A binary resource attached to a chat request, with its content as base64.
pub(crate) struct BinaryResource<'a> {
    /// The name to show for the resource: its `name`, or its URI.
    pub name: &'a str,

    /// The MIME type of the content, such as `image/png`.
    pub mime_type: &'a str,

    /// The content, encoded as standard base64.
    pub data: Cow<'a, str>,
}

impl BinaryResource<'_> {
    /// Whether the content is an image.
    pub(crate) fn is_image(&self) -> bool {
        self.mime_type.starts_with("image/")
    }

    /// The content as a `data:<mime type>;base64,<data>` URL.
    pub(crate) fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime_type, self.data)
    }
}

/// Return the binary resources among `resources`, in order.
///
/// Binary resources without a MIME type are skipped with a warning.
pub(crate) fn binary_resources(resources: &[Resource]) -> impl Iterator<Item = BinaryResource<'_>> {
    resources.iter().filter_map(|resource| {
        let data = resource.content.to_base64()?;
        let name = resource.display_name();

        let Some(mime_type) = resource.mime_type.as_deref() else {
            warn!(
                source = %name,
                "Binary attachment has no media type, skipping."
            );
            return None;
        };

        Some(BinaryResource {
            name,
            mime_type,
            data,
        })
    })
}

/// Return the images among `resources`, in order.
///
/// Non-image binary resources are skipped with a warning naming `provider`.
pub(crate) fn images<'a>(
    resources: &'a [Resource],
    provider: &'static str,
) -> impl Iterator<Item = BinaryResource<'a>> {
    binary_resources(resources).filter(move |resource| {
        if resource.is_image() {
            return true;
        }

        warn!(
            provider,
            source = %resource.name,
            media_type = resource.mime_type,
            "Unsupported binary attachment media type for provider, skipping."
        );

        false
    })
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
