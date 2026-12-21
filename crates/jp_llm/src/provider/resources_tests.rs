use super::*;

#[test]
fn a_message_without_text_resources_is_unchanged() {
    let image = Resource::blob("file:///logo.png", vec![1, 2, 3], "image/png");

    assert_eq!(
        text_with_documents("Describe the logo.".to_owned(), &[image]).unwrap(),
        "Describe the logo."
    );
}

#[test]
fn text_resources_precede_the_message_as_xml_documents() {
    let resources = [
        Resource::text("file:///notes.md", "The trip starts in Paris.").with_name("notes.md"),
        Resource::blob("file:///logo.png", vec![1, 2, 3], "image/png"),
        Resource::text("cmd://date", "Fri Dec 18 2026"),
    ];

    let text = text_with_documents("Where does the trip start?".to_owned(), &resources).unwrap();

    // A document is numbered by its position among all of the request's
    // resources, and an unnamed resource is named by its URI.
    assert_eq!(
        text,
        concat!(
            "<documents>\n",
            "  <document>\n",
            "    <index>0</index>\n",
            "    <source>notes.md</source>\n",
            "    <content>The trip starts in Paris.</content>\n",
            "  </document>\n",
            "  <document>\n",
            "    <index>2</index>\n",
            "    <source>cmd://date</source>\n",
            "    <content>Fri Dec 18 2026</content>\n",
            "  </document>\n",
            "</documents>\n",
            "\n",
            "Where does the trip start?",
        )
    );
}

#[test]
fn an_empty_message_is_the_documents_alone() {
    let notes = Resource::text("file:///notes.md", "Paris.").with_name("notes.md");

    assert_eq!(
        text_with_documents(String::new(), &[notes]).unwrap(),
        concat!(
            "<documents>\n",
            "  <document>\n",
            "    <index>0</index>\n",
            "    <source>notes.md</source>\n",
            "    <content>Paris.</content>\n",
            "  </document>\n",
            "</documents>",
        )
    );
}

#[test]
fn binary_resources_carry_their_content_as_base64() {
    let resources = [
        Resource::text("file:///notes.md", "Paris."),
        Resource::blob("file:///logo.png", b"blob".to_vec(), "image/png").with_name("logo.png"),
    ];

    let binary: Vec<_> = binary_resources(&resources)
        .map(|r| (r.name.to_owned(), r.is_image(), r.data_url()))
        .collect();

    assert_eq!(binary, vec![(
        "logo.png".to_owned(),
        true,
        "data:image/png;base64,YmxvYg==".to_owned()
    )]);
}

#[test]
fn a_binary_resource_without_a_media_type_is_skipped() {
    let mut resource = Resource::blob("file:///data.bin", b"blob".to_vec(), "image/png");
    resource.mime_type = None;

    assert_eq!(binary_resources(&[resource]).count(), 0);
}

#[test]
fn only_images_pass_the_image_filter() {
    let resources = [
        Resource::blob("file:///doc.pdf", b"%PDF".to_vec(), "application/pdf"),
        Resource::blob("file:///logo.png", b"blob".to_vec(), "image/png"),
    ];

    let names: Vec<_> = images(&resources, "test").map(|r| r.name).collect();

    assert_eq!(names, vec!["file:///logo.png"]);
}
