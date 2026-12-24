use jp_content::Resource;
use serde_json::{Value, json};

use super::*;

fn content(request: ChatRequest) -> Value {
    serde_json::to_value(user_content(request).unwrap()).unwrap()
}

#[test]
fn a_request_without_resources_is_plain_text() {
    assert_eq!(
        content(ChatRequest::from("Where does the trip start?")),
        json!("Where does the trip start?")
    );
}

/// The resources come first and the message last, so the question follows the
/// documents it is about.
#[test]
fn resources_precede_the_message_text() {
    let mut request = ChatRequest::from("Where does the trip start?");
    request.resources = vec![
        Resource::text("file:///notes.md", "Paris.").with_name("notes.md"),
        Resource::blob("file:///map.png", b"blob".to_vec(), "image/png").with_name("map.png"),
        Resource::blob("file:///plan.pdf", b"%PDF".to_vec(), "application/pdf")
            .with_name("plan.pdf"),
    ];

    assert_eq!(
        content(request),
        json!([
            {
                "type": "input_text",
                "text": concat!(
                    "<documents>\n",
                    "  <document>\n",
                    "    <index>0</index>\n",
                    "    <source>notes.md</source>\n",
                    "    <content>Paris.</content>\n",
                    "  </document>\n",
                    "</documents>",
                ),
            },
            { "type": "input_text", "text": "[Attached file: map.png]" },
            {
                "type": "input_image",
                "detail": "auto",
                "file_id": null,
                "image_url": "data:image/png;base64,YmxvYg==",
            },
            { "type": "input_text", "text": "[Attached file: plan.pdf]" },
            {
                "type": "input_file",
                "file_data": "data:application/pdf;base64,JVBERg==",
                "file_id": null,
                "filename": "plan.pdf",
            },
            { "type": "input_text", "text": "Where does the trip start?" },
        ])
    );
}

/// The label still tells the model a file was attached that it cannot see.
#[test]
fn an_unsupported_binary_resource_leaves_only_its_label() {
    let mut request = ChatRequest::from("What is in the archive?");
    request.resources =
        vec![Resource::blob("file:///a.zip", b"PK".to_vec(), "application/zip").with_name("a.zip")];

    assert_eq!(
        content(request),
        json!([
            { "type": "input_text", "text": "[Attached file: a.zip]" },
            { "type": "input_text", "text": "What is in the archive?" },
        ])
    );
}
