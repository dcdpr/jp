use serde_json::{Value, json};

use super::*;

fn blocks(resources: Vec<Resource>) -> Value {
    serde_json::to_value(document_blocks(resources)).unwrap()
}

#[test]
fn a_text_resource_is_a_plain_text_document_titled_with_its_name() {
    let resource = Resource::text("file:///notes.md", "The trip starts in Paris.")
        .with_name("notes.md")
        .with_description("Trip notes.");

    assert_eq!(
        blocks(vec![resource]),
        json!([{
            "type": "document",
            "source": {
                "type": "text",
                "media_type": "text/plain",
                "data": "The trip starts in Paris.",
            },
            "title": "notes.md",
            "context": "Trip notes.",
        }])
    );
}

#[test]
fn a_resource_without_a_name_is_titled_with_its_uri() {
    let resource = Resource::text("cmd://date", "Fri Dec 18 2026");

    assert_eq!(
        blocks(vec![resource]),
        json!([{
            "type": "document",
            "source": {
                "type": "text",
                "media_type": "text/plain",
                "data": "Fri Dec 18 2026",
            },
            "title": "cmd://date",
        }])
    );
}

#[test]
fn a_pdf_is_a_base64_document() {
    let resource =
        Resource::blob("file:///doc.pdf", b"%PDF".to_vec(), "application/pdf").with_name("doc.pdf");

    assert_eq!(
        blocks(vec![resource]),
        json!([{
            "type": "document",
            "source": {
                "type": "base64",
                "media_type": "application/pdf",
                "data": "JVBERg==",
            },
            "title": "doc.pdf",
        }])
    );
}

#[test]
fn an_image_is_a_document_holding_one_image_block() {
    let resource =
        Resource::blob("file:///logo.png", b"blob".to_vec(), "image/png").with_name("logo.png");

    assert_eq!(
        blocks(vec![resource]),
        json!([{
            "type": "document",
            "source": {
                "type": "content",
                "content": [{
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": "YmxvYg==",
                    },
                }],
            },
            "title": "logo.png",
        }])
    );
}

/// Anthropic does not accept this media type, so the resource is omitted and
/// the remaining resources keep their order.
#[test]
fn an_unsupported_binary_resource_is_skipped() {
    let resources = vec![
        Resource::text("file:///a.md", "a"),
        Resource::blob("file:///archive.zip", b"PK".to_vec(), "application/zip"),
        Resource::text("file:///b.md", "b"),
    ];

    assert_eq!(
        blocks(resources),
        json!([
            {
                "type": "document",
                "source": { "type": "text", "media_type": "text/plain", "data": "a" },
                "title": "file:///a.md",
            },
            {
                "type": "document",
                "source": { "type": "text", "media_type": "text/plain", "data": "b" },
                "title": "file:///b.md",
            },
        ])
    );
}

#[test]
fn a_binary_resource_without_a_media_type_is_skipped() {
    let mut resource = Resource::blob("file:///data.bin", b"blob".to_vec(), "image/png");
    resource.mime_type = None;

    assert_eq!(blocks(vec![resource]), json!([]));
}
